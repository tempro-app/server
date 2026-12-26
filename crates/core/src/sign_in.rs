//! Signing in to the panel with a one-time code sent by email.
//!
//! Whoever asks for a code gets a [`SignInChallenge`], a secret that only
//! that browser has, and the member gets a [`SignInCode`]. Signing in takes
//! both. Storage keeps the hash of the challenge and a [`CodeHash`] over that
//! hash and the code:
//!
//! - Six digits alone are found from any hash in no time. Whoever reads a copy
//!   of the database finds the code too, but it opens nothing without the
//!   challenge, which has 256 random bits and is not there.
//! - Knowing the email of a member is not enough to try codes, nor to use up
//!   the attempts of the code that the member is about to write.
//!
//! What this does not stop is somebody who reads the database *while* asking
//! for a code: they have a challenge of their own. Such a person needs no code.

mod secret;
#[cfg(test)]
mod tests;

use core::fmt;
use std::num::NonZeroU32;

use jiff::{SignedDuration, Timestamp};
use sha2::{Digest, Sha256};

use crate::ids::{JobId, SignInId};
use crate::job::{JobError, JobKind, JobPayload, NewJob};
use crate::member::MemberEmail;

pub use secret::{DeviceToken, SecretHash, SessionToken, SignInChallenge};

/// How long a code works after it was asked for.
pub const CODE_TTL: SignedDuration = SignedDuration::from_mins(10);

/// How many wrong codes one challenge takes.
pub const MAX_WRONG_CODES: u32 = 5;

/// How many codes one [`CodeSlot`] gets within each period. With
/// [`MAX_WRONG_CODES`] guesses each, somebody who tries an email day and night
/// from many addresses guesses 75 times a day: once in a million each. A browser
/// only gets a slot of its own by signing in ([`MAX_DEVICES`]).
pub const CODE_LIMITS: [(usize, SignedDuration); 2] = [
    (5, SignedDuration::from_hours(1)),
    (15, SignedDuration::from_hours(24)),
];

/// A session ends when nobody used it for this long.
pub const SESSION_IDLE: SignedDuration = SignedDuration::from_hours(7 * 24);

/// A session ends this long after signing in, used or not.
pub const SESSION_MAX: SignedDuration = SignedDuration::from_hours(30 * 24);

/// How long after signing in a session may offer or accept the ownership of a
/// business.
pub const RECENT_SIGN_IN: SignedDuration = SignedDuration::from_mins(10);

/// How far apart the clocks of two servers may be.
const CLOCK_SKEW: SignedDuration = SignedDuration::from_mins(1);

/// How stale the stored last use of a session may be: writing it on every
/// request would make each of them a write.
pub const SESSION_TOUCH: SignedDuration = SignedDuration::from_hours(1);

/// How long a browser is remembered after signing in ([`CodeSlot::of_device`]).
pub const DEVICE_TTL: SignedDuration = SignedDuration::from_hours(180 * 24);

/// How many browsers are remembered for one email: the newest. Each one has a
/// [`CodeSlot`] of its own, so without a limit they would add up.
pub const MAX_DEVICES: u32 = 10;

/// The job that emails a code.
pub const SIGN_IN_CODE: JobKind = JobKind::from_static("panel.sign_in_code");

/// The name of the request in the payload of the job.
pub const SIGN_IN_FIELD: &str = "sign_in_id";

/// With the default waits, about as many as fit in [`CODE_TTL`].
const MAX_ATTEMPTS: NonZeroU32 = NonZeroU32::MIN.saturating_add(5);

/// The job that emails the code of a request, due at once. The payload names
/// the request only: the code does not exist until the job runs.
///
/// # Errors
/// None in practice: the payload has a valid field name.
pub fn sign_in_job(id: JobId, request: SignInId, now: Timestamp) -> Result<NewJob, JobError> {
    let payload = JobPayload::of_ids(&[(SIGN_IN_FIELD, request.as_uuid())]);
    payload.map(|payload| NewJob {
        id,
        kind: SIGN_IN_CODE,
        payload,
        run_at: now,
        max_attempts: MAX_ATTEMPTS,
    })
}

/// Six decimal digits, sent by email. `Debug` never shows them.
#[derive(Clone, PartialEq, Eq)]
pub struct SignInCode([u8; 6]);

impl SignInCode {
    const COUNT: u32 = 1_000_000;

    /// A code from secure random bytes, each of the million equally likely:
    /// numbers past the last whole million are thrown away. `None` when that
    /// happens to all eight, which nobody will see (one in 10²⁹).
    #[must_use]
    pub fn from_random(bytes: &[u8; 32]) -> Option<Self> {
        const FAIR: u32 = u32::MAX / SignInCode::COUNT * SignInCode::COUNT;
        let mut numbers = bytes
            .chunks_exact(4)
            .map(|chunk| u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
        let mut rest = numbers.find(|number| *number < FAIR)?;
        let mut digits = [b'0'; 6];
        for digit in digits.iter_mut().rev() {
            *digit += (rest % 10).to_le_bytes()[0];
            rest /= 10;
        }
        Some(Self(digits))
    }

    /// Reads a code somebody wrote; white space around it is ignored. `None`
    /// for anything but six digits.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let digits: [u8; 6] = text.trim().as_bytes().try_into().ok()?;
        digits
            .iter()
            .all(u8::is_ascii_digit)
            .then_some(Self(digits))
    }

    /// The digits. Only for the email.
    #[must_use]
    pub fn reveal(&self) -> String {
        self.0.iter().copied().map(char::from).collect()
    }

    /// The hash to store for a request, and to compare with.
    #[must_use]
    pub fn hash(&self, challenge: &SecretHash) -> CodeHash {
        let mut hash = Sha256::new();
        hash.update(b"tempro.sign_in_code.1");
        hash.update(challenge.as_bytes());
        hash.update(self.0);
        CodeHash(hash.finalize().into())
    }
}

impl fmt::Debug for SignInCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SignInCode(redacted)")
    }
}

/// The hash of a code and the challenge it belongs to. No `PartialEq`: only
/// [`CodeHash::matches`] compares.
#[derive(Clone, Copy)]
pub struct CodeHash([u8; 32]);

// Six digits are quickly found from it.
impl fmt::Debug for CodeHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CodeHash(redacted)")
    }
}

impl CodeHash {
    /// Wraps a stored hash.
    #[must_use]
    pub const fn new(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// The bytes to store.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Whether both are the same, in a time that does not depend on where they
    /// differ.
    #[must_use]
    pub fn matches(&self, other: &Self) -> bool {
        let pairs = self.0.iter().zip(&other.0);
        let difference = pairs.fold(0, |all, (a, b)| core::hint::black_box(all | (a ^ b)));
        difference == 0
    }
}

/// Whose requests for codes are counted together. At most one code of a slot
/// works at a time: the last one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodeSlot([u8; 32]);

impl CodeSlot {
    /// Everybody who asks for a code for this email from a browser that never
    /// signed in with it, wherever they are.
    #[must_use]
    pub fn of_email(email: &MemberEmail) -> Self {
        Self::of(b"tempro.slot.email.1", email.as_str().as_bytes())
    }

    /// A browser that signed in before. It has a slot of its own, so a
    /// stranger who asks for codes all day neither stops its member from
    /// getting one nor invalidates it.
    #[must_use]
    pub fn of_device(device: &SecretHash) -> Self {
        Self::of(b"tempro.slot.device.1", device.as_bytes())
    }

    fn of(domain: &[u8], who: &[u8]) -> Self {
        let mut hash = Sha256::new();
        hash.update(domain);
        hash.update(who);
        Self(hash.finalize().into())
    }

    /// The bytes to store.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

/// How long to wait for the next code of a slot that asked at these instants,
/// or `None` to send one now.
#[must_use]
pub fn code_wait(asked: &[Timestamp], now: Timestamp) -> Option<SignedDuration> {
    let wait = |(limit, period): (usize, SignedDuration)| {
        let mut ends: Vec<_> = asked
            .iter()
            .map(|at| period - now.duration_since(*at))
            .filter(SignedDuration::is_positive)
            .collect();
        // Enough of them have to end to leave room for one more.
        ends.sort_unstable();
        let first = ends.len().checked_sub(limit)?;
        ends.get(first).copied()
    };
    CODE_LIMITS.into_iter().filter_map(wait).max()
}

/// A stored request for a code.
#[derive(Debug, Clone, Copy)]
pub struct PendingCode {
    /// The hash of the code, once there is one: never for an email that is not
    /// a member.
    pub code: Option<CodeHash>,
    /// Wrong codes so far.
    pub wrong: u32,
    /// When it was asked for.
    pub asked: Timestamp,
    /// Whether it was used, another request took its place, or the member
    /// signed out everywhere.
    pub closed: bool,
}

/// What a code is worth.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeVerdict {
    /// It opens a session. Close the request.
    Right,
    /// Count it.
    Wrong,
    /// No code works for this request any more.
    Closed,
}

impl PendingCode {
    /// Whether some code can still work.
    #[must_use]
    pub fn is_open(&self, now: Timestamp) -> bool {
        !self.closed && self.wrong < MAX_WRONG_CODES && now.duration_since(self.asked) < CODE_TTL
    }

    /// Judges a code.
    #[must_use]
    pub fn check(&self, given: &CodeHash, now: Timestamp) -> CodeVerdict {
        if !self.is_open(now) {
            CodeVerdict::Closed
        } else if self.code.is_some_and(|code| code.matches(given)) {
            CodeVerdict::Right
        } else {
            CodeVerdict::Wrong
        }
    }
}

/// Whether a session that began at `created` may do what an older one, perhaps
/// stolen since, must not: it began with a code from the email of the member at
/// most [`RECENT_SIGN_IN`] ago. That says nothing about who uses it now.
///
/// Another server may have written `created`, so it may be up to a minute after
/// `now`.
#[must_use]
pub fn is_recent_sign_in(created: Timestamp, now: Timestamp) -> bool {
    let age = now.duration_since(created);
    -CLOCK_SKEW <= age && age <= RECENT_SIGN_IN
}

/// When a session began and was last used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionTimes {
    /// When the member signed in.
    pub created: Timestamp,
    /// The stored last use.
    pub used: Timestamp,
}

impl SessionTimes {
    /// Whether the session still works.
    #[must_use]
    pub fn is_live(&self, now: Timestamp) -> bool {
        now.duration_since(self.created) < SESSION_MAX
            && now.duration_since(self.used) < SESSION_IDLE
    }

    /// Whether to store a new last use.
    #[must_use]
    pub fn is_stale(&self, now: Timestamp) -> bool {
        now.duration_since(self.used) >= SESSION_TOUCH
    }
}
