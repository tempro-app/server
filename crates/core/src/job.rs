//! Background jobs: work that must happen after a command, such as an email.
//!
//! A job is stored in the transaction of the command that causes it and run
//! later by a worker, **at least once** (see [`crate::ports::JobQueue`]).
//!
//! A payload holds identifiers only: never a name, a phone, an email or a
//! token. Whoever handles the job reads the current data by its identifiers.
//! So a job copies no personal data, and never acts on data that changed.

mod retry;
#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;

use jiff::Timestamp;
use uuid::Uuid;

use crate::ids::{JobId, TenantId};

pub use retry::{RetryPolicy, RetryPolicyError};

/// The longest [`JobKind`] or [`JobErrorCode`], in bytes.
pub const MAX_JOB_NAME_LEN: usize = 64;

/// Why a job value is invalid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum JobError {
    /// A kind, or a field of a payload, is not a plain short name.
    #[error("a job name has 1 to 64 characters: a lower-case letter, then a-z, 0-9, `_` or `.`")]
    InvalidName,
}

/// Whether `name` is a lower-case letter followed by `a-z`, `0-9`, `_` or `.`.
const fn is_name(name: &str) -> bool {
    let [first, rest @ ..] = name.as_bytes() else {
        return false;
    };
    let mut rest = rest;
    let mut valid = first.is_ascii_lowercase() && name.len() <= MAX_JOB_NAME_LEN;
    while let [byte, tail @ ..] = rest {
        valid = valid && matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.');
        rest = tail;
    }
    valid
}

/// What a job does, for example `booking.confirmation`. It selects the
/// handler and is stored, so it never changes once released.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct JobKind(Cow<'static, str>);

impl JobKind {
    /// A kind known at compile time, meant for constants.
    ///
    /// # Panics
    /// When `name` is not valid; in a constant that is a compile error.
    #[must_use]
    pub const fn from_static(name: &'static str) -> Self {
        assert!(is_name(name), "invalid job name");
        Self(Cow::Borrowed(name))
    }

    /// A kind read from storage.
    ///
    /// # Errors
    /// [`JobError::InvalidName`].
    pub fn parse(name: String) -> Result<Self, JobError> {
        if is_name(&name) {
            Ok(Self(Cow::Owned(name)))
        } else {
            Err(JobError::InvalidName)
        }
    }

    /// The name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for JobKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Why an attempt failed, as a stable code that is stored and logged. It is
/// written in the source, so it cannot carry the data of a customer or the
/// message of another system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct JobErrorCode(&'static str);

impl JobErrorCode {
    /// The last allowed attempt neither finished nor failed before its lease
    /// ended: most likely the process stopped.
    pub const LEASE_EXPIRED: Self = Self::new("lease_expired");

    /// Wraps a code, meant for constants.
    ///
    /// # Panics
    /// When `code` is not valid; in a constant that is a compile error.
    #[must_use]
    pub const fn new(code: &'static str) -> Self {
        assert!(is_name(code), "invalid job name");
        Self(code)
    }

    /// The code.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        self.0
    }
}

impl fmt::Display for JobErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

/// The input of a job: a JSON object of identifiers. `Debug` never shows it.
#[derive(Clone, PartialEq, Eq)]
pub struct JobPayload(String);

impl JobPayload {
    /// A payload of named identifiers. There is no way to put anything else
    /// into a [`NewJob`], on purpose. The last one wins when a name repeats.
    ///
    /// # Errors
    /// [`JobError::InvalidName`].
    pub fn of_ids(ids: &[(&'static str, Uuid)]) -> Result<Self, JobError> {
        let ids: BTreeMap<_, _> = ids.iter().copied().collect();
        if !ids.keys().all(|name| is_name(name)) {
            return Err(JobError::InvalidName);
        }
        // Neither a name nor a UUID has anything to escape.
        let fields: Vec<_> = ids
            .iter()
            .map(|(name, id)| format!("\"{name}\":\"{id}\""))
            .collect();
        Ok(Self(format!("{{{}}}", fields.join(","))))
    }

    /// The JSON text.
    #[must_use]
    pub fn as_json(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for JobPayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("JobPayload(redacted)")
    }
}

/// The payload of a job read from the queue. A type of its own, so that text
/// that comes from anywhere else cannot get into a new job. `Debug` never
/// shows it.
#[derive(Clone, PartialEq, Eq)]
pub struct StoredPayload(String);

impl StoredPayload {
    /// The JSON text as stored.
    #[must_use]
    pub const fn new(json: String) -> Self {
        Self(json)
    }

    /// The JSON text.
    #[must_use]
    pub fn as_json(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for StoredPayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StoredPayload(redacted)")
    }
}

/// A job to store. Its tenant is that of the command or of the call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewJob {
    /// A fresh random identifier.
    pub id: JobId,
    /// What to do.
    pub kind: JobKind,
    /// With which rows.
    pub payload: JobPayload,
    /// Not before this instant, rounded up to a whole second.
    pub run_at: Timestamp,
    /// How many times it may be started before it is given up.
    pub max_attempts: std::num::NonZeroU32,
}

/// A job taken by a worker, which holds it until its lease ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimedJob {
    /// The same in every attempt: the idempotency key for whatever the
    /// handler calls.
    pub id: JobId,
    /// The business it belongs to.
    pub tenant: TenantId,
    /// What to do.
    pub kind: JobKind,
    /// With which rows.
    pub payload: StoredPayload,
    /// When it was due.
    pub run_at: Timestamp,
    /// The number of this attempt; the first is 1.
    pub attempt: u32,
    /// The last attempt allowed.
    pub max_attempts: u32,
}

impl ClaimedJob {
    /// What proves that this attempt still holds the job.
    #[must_use]
    pub const fn claim(&self) -> JobClaim {
        JobClaim {
            id: self.id,
            attempt: self.attempt,
        }
    }

    /// Whether a failure now is final.
    #[must_use]
    pub const fn is_last_attempt(&self) -> bool {
        self.attempt >= self.max_attempts
    }
}

/// The fence of a claimed job. A later claim has another attempt number, so
/// a worker that lost its lease cannot change a job that another one holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobClaim {
    /// The job.
    pub id: JobId,
    /// The attempt that claimed it.
    pub attempt: u32,
}
