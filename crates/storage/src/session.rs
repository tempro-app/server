//! The backend-neutral seam between the command flows and the databases.
//!
//! A [`Session`] is one open transaction scoped to one tenant. The flows in
//! [`crate::engine`] are written once against this trait; the SQLite and
//! PostgreSQL adapters implement it with their own SQL. Instants are whole
//! seconds since the Unix epoch at this level.

use std::future::Future;

use tempro_core::{EntryStatus, StorageError};
use uuid::Uuid;

use crate::business_session::BusinessSession;
use crate::configuration_session::ConfigurationSession;
use crate::email_session::EmailSession;
use crate::job_session::JobSession;
use crate::ownership_session::OwnershipSession;
use crate::panel_session::PanelSession;
use crate::team_session::TeamSession;

/// The kind of an agenda entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Appointment,
    Block,
}

impl Kind {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Appointment => "appointment",
            Self::Block => "block",
        }
    }

    pub(crate) fn parse(value: &str) -> Result<Self, StorageError> {
        match value {
            "appointment" => Ok(Self::Appointment),
            "block" => Ok(Self::Block),
            other => Err(StorageError::Corrupt(format!("unknown kind `{other}`"))),
        }
    }
}

pub(crate) fn parse_status(value: &str) -> Result<EntryStatus, StorageError> {
    match value {
        "active" => Ok(EntryStatus::Active),
        "cancelled" => Ok(EntryStatus::Cancelled),
        other => Err(StorageError::Corrupt(format!("unknown status `{other}`"))),
    }
}

/// One row of `agenda_entries`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EntryRow {
    pub(crate) id: Uuid,
    pub(crate) staff: Uuid,
    pub(crate) kind: Kind,
    pub(crate) booking: Option<Uuid>,
    pub(crate) start: i64,
    pub(crate) service_end: Option<i64>,
    pub(crate) blocked_until: i64,
    pub(crate) status: EntryStatus,
}

/// The outcome of a guarded write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Write {
    Done,
    /// The overlap guard fired (`23P01` or the SQLite overlap hit).
    Overlap,
    /// PostgreSQL resolved a lock cycle between two inserts of overlapping
    /// ranges by aborting this one (`40P01`, `40001`). The statement is rolled
    /// back (to the savepoint); the other writer holds an overlapping row
    /// that may or may not commit, so the caller re-validates and retries.
    Contended,
}

/// An idempotency key being claimed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KeyClaim {
    pub(crate) operation: &'static str,
    pub(crate) caller: String,
    pub(crate) key: Uuid,
    pub(crate) payload_hash: [u8; 32],
    pub(crate) now: i64,
    pub(crate) expires_at: i64,
}

/// The result of the claiming statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Claim {
    /// The key was free (or expired and reclaimed in the same statement).
    Claimed,
    /// A live claim exists.
    Existing(StoredKey),
}

/// What a live idempotency key holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StoredKey {
    pub(crate) payload_hash: Vec<u8>,
    pub(crate) response: Option<String>,
}

/// An open transaction scoped to one tenant.
pub(crate) trait Session: Send + Sized {
    /// The configuration version of a staff member, locking its row
    /// (`FOR UPDATE`) on PostgreSQL: writers of one professional are
    /// serialized, and a configuration change takes the same lock. Callers
    /// lock several professionals in ascending id order, which keeps lock
    /// cycles (and the 1 s deadlock detection delay) away. `None` when the
    /// staff member does not exist.
    fn lock_staff(
        &mut self,
        staff: Uuid,
    ) -> impl Future<Output = Result<Option<i64>, StorageError>> + Send;

    /// Active entries of `staff` whose blocked range intersects
    /// `[start, end)`.
    fn load_active(
        &mut self,
        staff: Uuid,
        start: i64,
        end: i64,
    ) -> impl Future<Output = Result<Vec<EntryRow>, StorageError>> + Send;

    /// One entry by id, locked (`FOR UPDATE`) when `lock`.
    fn find_entry(
        &mut self,
        id: Uuid,
        lock: bool,
    ) -> impl Future<Output = Result<Option<EntryRow>, StorageError>> + Send;

    /// Inserts an active entry behind the overlap guard.
    fn insert_entry(
        &mut self,
        row: &EntryRow,
    ) -> impl Future<Output = Result<Write, StorageError>> + Send;

    /// Moves an active appointment in place behind the overlap guard.
    fn move_entry(
        &mut self,
        id: Uuid,
        staff: Uuid,
        start: i64,
        service_end: i64,
        blocked_until: i64,
    ) -> impl Future<Output = Result<Write, StorageError>> + Send;

    /// `active` to `cancelled`, guarded by `status = 'active'`. Returns
    /// whether a row changed.
    fn cancel_entry(
        &mut self,
        id: Uuid,
        kind: Kind,
    ) -> impl Future<Output = Result<bool, StorageError>> + Send;

    fn savepoint(&mut self) -> impl Future<Output = Result<(), StorageError>> + Send;
    fn rollback_to_savepoint(&mut self) -> impl Future<Output = Result<(), StorageError>> + Send;
    fn release_savepoint(&mut self) -> impl Future<Output = Result<(), StorageError>> + Send;

    /// `INSERT ... ON CONFLICT DO UPDATE ... WHERE expired`: claims a free or
    /// expired key; otherwise reports the live claim.
    fn claim_key(
        &mut self,
        claim: &KeyClaim,
    ) -> impl Future<Output = Result<Claim, StorageError>> + Send;

    /// Stores the response of the command that holds the claim.
    fn complete_key(
        &mut self,
        claim: &KeyClaim,
        appointment: Uuid,
        response: &str,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    fn create_tenant(&mut self) -> impl Future<Output = Result<(), StorageError>> + Send;
    fn create_staff(
        &mut self,
        staff: Uuid,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Increments and returns the configuration version.
    fn bump_config(
        &mut self,
        staff: Uuid,
    ) -> impl Future<Output = Result<Option<i64>, StorageError>> + Send;

    fn commit(self) -> impl Future<Output = Result<(), StorageError>> + Send;
    fn rollback(self) -> impl Future<Output = Result<(), StorageError>> + Send;
}

/// Opens sessions.
pub(crate) trait Backend: Send + Sync {
    type Session: BusinessSession
        + ConfigurationSession
        + EmailSession
        + JobSession
        + OwnershipSession
        + PanelSession
        + TeamSession;

    /// Starts a transaction for `tenant`. `write` selects `BEGIN IMMEDIATE`
    /// on SQLite.
    fn begin(
        &self,
        tenant: Uuid,
        write: bool,
    ) -> impl Future<Output = Result<Self::Session, StorageError>> + Send;

    /// Starts a read-only transaction whose statements all see the same
    /// snapshot of the database.
    fn begin_snapshot(
        &self,
        tenant: Uuid,
    ) -> impl Future<Output = Result<Self::Session, StorageError>> + Send;

    /// Starts a transaction of the sign-in to the panel, which has no tenant
    /// until [`PanelSession::enter`].
    fn begin_panel(
        &self,
        write: bool,
    ) -> impl Future<Output = Result<Self::Session, StorageError>> + Send;

    /// A round trip to the database.
    fn ping(&self) -> impl Future<Output = Result<(), StorageError>> + Send;
}
