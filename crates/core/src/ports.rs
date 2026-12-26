//! Storage ports: what the domain needs from persistence. The two other ports
//! here are [`HumanVerifier`], for requests of anonymous customers, and
//! [`EmailSender`].
//!
//! The traits here are implemented by the adapters of `tempro-storage`
//! (SQLite and PostgreSQL). They carry **data in, data out** only: the core
//! stays free of IO and of any async runtime (the trait methods return
//! `impl Future + Send`, which needs no runtime crate).
//!
//! # Contract every adapter honours
//!
//! - Two *active* agenda entries (appointments and blocks) of one
//!   professional of one tenant never have overlapping blocked ranges
//!   ([`crate::Appointment::conflicts_with`]), independently of any grid,
//!   step, service or schedule version.
//! - Commands re-validate with [`crate::BookableDay::check_start`] inside the
//!   transaction, against the current appointments and blocks. A start that
//!   lost a race is reported as [`Rejection::Taken`], never as an overlap.
//! - Any failure rolls back the whole command, including its idempotency
//!   claim: failed outcomes are never stored.
//! - Nothing secret is ever stored through these ports: the stored command
//!   response holds identifiers and times only (see [`AppointmentView`]).
//!
//! # Configuration versions
//!
//! A caller reads schedules, services and policies together with each staff
//! member's [`StaffConfig::config_version`]
//! ([`BusinessDirectory::load_business`]); the adapter locks the staff row inside the
//! command transaction and rejects a stale version with
//! [`StorageError::StaleConfiguration`]. A write through
//! [`BusinessConfigStore`] or [`ConfigurationStore`] (and
//! [`StaffRegistry::bump_config_version`]) takes the same lock and bumps the
//! version of every professional whose bookings it affects, so changes and
//! bookings race safely. [`ConfigurationStore::change_settings`] affects all of
//! them or none: nobody's when only the name, the locale or the emails change
//! ([`SettingsChange::affects_bookings`](crate::SettingsChange::affects_bookings)).
//!
//! All of them also bump the one version the whole configuration of the
//! business has ([`crate::Configuration::version`]). It keeps two people at the
//! panel from overwriting each other; bookings do not look at it.

mod business;
mod email;
mod jobs;
mod ownership;
mod panel;
mod verification;

use core::future::Future;

use jiff::{SignedDuration, Timestamp};

use crate::appointment::Appointment;
use crate::availability::{BusinessCalendar, ProfessionalAgenda, Rejection, ServiceTiming};
use crate::booking::{BookingRecord, CustomerPolicy};
use crate::configuration::LimitError;
use crate::days_off::DayRange;
use crate::ids::{AppointmentId, BlockId, BookingId, IdempotencyKey, StaffId, TenantId, UserId};
use crate::job::NewJob;
use crate::ownership::OwnershipError;
use crate::schedule::WeeklySchedule;
use crate::team::TeamError;
use crate::time_range::TimeRange;

pub use business::{
    BookingDirectory, BusinessConfigStore, BusinessDirectory, ConfigurationStore, StorageHealth,
};
pub use email::{
    BookingEmailStore, BookingLinks, DeliveryError, DeliveryFuture, EmailDecision, EmailMessage,
    EmailRequest, EmailSender,
};
pub use jobs::{ClaimRequest, ClaimedJobs, JobQueue, Settlement};
pub use ownership::{
    AcceptOwnership, ForgetTransfer, HandOverOwnership, OfferOwnership, OwnershipNotice,
    OwnershipNoticeRequest, OwnershipStore,
};
pub use panel::{
    CodeEmail, CodeOutcome, CodeRequest, CodeToIssue, LiveSession, MemberStore, OpenedSession,
    SignIn, SignInStore,
};
pub use verification::{
    HumanVerifier, Verification, VerificationError, VerificationFuture, VerificationToken,
};

/// How long a claimed idempotency key stays valid (24 hours).
pub const IDEMPOTENCY_TTL: SignedDuration = SignedDuration::from_hours(24);

/// The commands that accept an `Idempotency-Key`. Keys are scoped by
/// operation, so one key may be used once per operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Operation {
    /// Creating a booking.
    Book,
    /// Moving an appointment.
    Reschedule,
    /// Cancelling an appointment.
    Cancel,
}

impl Operation {
    /// The stable name stored with the key.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Book => "book",
            Self::Reschedule => "reschedule",
            Self::Cancel => "cancel",
        }
    }
}

/// Who issues a command, the second part of the idempotency scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Caller {
    /// A business user (owner, admin, staff member).
    Business(UserId),
    /// A customer acting through the manage link of a booking.
    Customer(BookingId),
    /// An anonymous customer making a new booking: scoped by tenant only.
    Anonymous,
}

impl Caller {
    /// The stable scope string stored with the key.
    #[must_use]
    pub fn scope(&self) -> String {
        match self {
            Self::Business(user) => format!("business:{}", user.as_uuid()),
            Self::Customer(booking) => format!("customer:{}", booking.as_uuid()),
            Self::Anonymous => "anonymous".to_owned(),
        }
    }
}

/// A SHA-256 (or any 32-byte) digest of the request payload, computed by the
/// caller. The same key with a different digest is a client error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PayloadHash([u8; 32]);

impl PayloadHash {
    /// Wraps a digest.
    #[must_use]
    pub const fn new(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// The digest bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

/// The `Idempotency-Key` of one command and what it is bound to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdempotencyRequest {
    /// The client-generated key.
    pub key: IdempotencyKey,
    /// Who issues the command.
    pub caller: Caller,
    /// Digest of the request payload.
    pub payload_hash: PayloadHash,
}

/// Lifecycle of an agenda entry. The only transition is
/// `Active` to `Cancelled`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EntryStatus {
    /// Occupies the agenda.
    Active,
    /// Freed; kept for audit, never restored.
    Cancelled,
}

impl EntryStatus {
    /// The stable name stored in the `status` column.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Cancelled => "cancelled",
        }
    }
}

/// A stored appointment as returned by commands. This is also the stored
/// idempotent response: identifiers and times only, never a manage token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppointmentView {
    /// The appointment.
    pub id: AppointmentId,
    /// The booking that owns it.
    pub booking: BookingId,
    /// The professional.
    pub staff: StaffId,
    /// The snapshot of the service and blocked ranges.
    pub appointment: Appointment,
    /// Active or cancelled.
    pub status: EntryStatus,
}

/// The result of a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandOutcome {
    /// The appointment after the command (or as first stored, on a replay).
    pub appointment: AppointmentView,
    /// `true` when the stored response of an earlier identical request was
    /// returned and the command did not run again.
    pub replayed: bool,
}

/// A professional's configuration as the caller read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaffConfig {
    /// The professional.
    pub staff: StaffId,
    /// Weekly shifts, interpreted in the business time zone.
    pub schedule: WeeklySchedule,
    /// The version read together with `schedule` and `days_off`.
    pub config_version: u64,
    /// The days the professional does not work, whatever the schedule.
    pub days_off: Vec<DayRange>,
}

/// Books `service` at `start` with the first of `candidates` that can take it.
#[derive(Debug, Clone)]
pub struct BookRequest {
    /// The tenant.
    pub tenant: TenantId,
    /// Time zone, opening hours and booking policy of the business.
    pub calendar: BusinessCalendar,
    /// Duration and buffer to snapshot.
    pub service: ServiceTiming,
    /// The current instant (the booking window is relative to it).
    pub now: Timestamp,
    /// The requested start.
    pub start: Timestamp,
    /// The booking that owns the new appointment.
    pub booking: BookingId,
    /// The identifier of the new appointment.
    pub appointment: AppointmentId,
    /// Professionals to try in order. One entry books that professional; the
    /// ordered `professionals` of an [`crate::OpenSlot`] are the "any
    /// professional" case. Must not be empty.
    pub candidates: Vec<StaffConfig>,
    /// The booking row to store in the same transaction, with the limit of
    /// active bookings per phone to enforce. `None` stores only the
    /// appointment.
    pub record: Option<BookingRecord>,
    /// Idempotency key of the command, if the client sent one.
    pub idempotency: Option<IdempotencyRequest>,
    /// Jobs to store in the same transaction. A command that fails or replays
    /// stores none.
    pub jobs: Vec<NewJob>,
}

/// Moves an active appointment to a new start, keeping its duration and
/// buffer snapshot unless `service` replaces them.
#[derive(Debug, Clone)]
pub struct RescheduleRequest {
    /// The tenant.
    pub tenant: TenantId,
    /// The appointment to move.
    pub appointment: AppointmentId,
    /// Time zone, opening hours and booking policy of the business.
    pub calendar: BusinessCalendar,
    /// The appointment's professional as read by the caller.
    pub staff: StaffConfig,
    /// The explicit service change; `None` keeps the stored duration/buffer.
    pub service: Option<ServiceTiming>,
    /// The current instant.
    pub now: Timestamp,
    /// The new start.
    pub start: Timestamp,
    /// Set when the customer (not the business) moves it: the minimum notice
    /// is checked inside the transaction against the stored start.
    pub customer_policy: Option<CustomerPolicy>,
    /// Idempotency key of the command, if the client sent one.
    pub idempotency: Option<IdempotencyRequest>,
    /// Jobs to store in the same transaction, as in [`BookRequest::jobs`]. An
    /// appointment that already had this start stores none.
    pub jobs: Vec<NewJob>,
}

/// Cancels an appointment (`Active` to `Cancelled`); cancelling twice is not
/// an error.
#[derive(Debug, Clone)]
pub struct CancelRequest {
    /// The tenant.
    pub tenant: TenantId,
    /// The appointment to cancel.
    pub appointment: AppointmentId,
    /// The current instant (idempotency expiry, notice).
    pub now: Timestamp,
    /// Set when the customer (not the business) cancels: the minimum notice
    /// is checked inside the transaction against the stored start. An already
    /// cancelled appointment succeeds whatever the notice.
    pub customer_policy: Option<CustomerPolicy>,
    /// Idempotency key of the command, if the client sent one.
    pub idempotency: Option<IdempotencyRequest>,
    /// Jobs to store in the same transaction, as in [`BookRequest::jobs`]. An
    /// appointment that was already cancelled stores none.
    pub jobs: Vec<NewJob>,
}

/// Blocks `range` of a professional, merging overlapping blocks.
#[derive(Debug, Clone, Copy)]
pub struct BlockRequest {
    /// The tenant.
    pub tenant: TenantId,
    /// The professional.
    pub staff: StaffId,
    /// The identifier of the resulting (merged) block.
    pub block: BlockId,
    /// The time to block.
    pub range: TimeRange,
}

/// The result of [`BlockStore::create_block`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockOutcome {
    /// The stored block: the union of the request and the merged blocks.
    pub block: BlockId,
    /// Its range.
    pub range: TimeRange,
    /// The earlier blocks absorbed (and cancelled) by the merge.
    pub merged: Vec<BlockId>,
}

/// An active appointment that prevents blocking a range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConflictingAppointment {
    /// The appointment.
    pub id: AppointmentId,
    /// Its snapshot.
    pub appointment: Appointment,
}

/// Active appointments and blocks of one professional loaded for a window.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoadedAgenda {
    /// Active appointments whose blocked range intersects the window.
    pub appointments: Vec<Appointment>,
    /// Active blocks intersecting the window.
    pub blocks: Vec<TimeRange>,
}

impl LoadedAgenda {
    /// The availability input for `schedule` without `days_off`.
    #[must_use]
    pub fn agenda<'a>(
        &'a self,
        schedule: &'a WeeklySchedule,
        days_off: &'a [DayRange],
    ) -> ProfessionalAgenda<'a> {
        ProfessionalAgenda {
            schedule,
            days_off,
            appointments: &self.appointments,
            blocks: &self.blocks,
        }
    }
}

/// Why a storage command failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StorageError {
    /// The start cannot be booked. [`Rejection::Taken`] covers both the
    /// engine's overlap check and the storage guard (`23P01` / overlap hit).
    #[error("booking rejected: {0}")]
    Rejected(#[from] Rejection),
    /// The idempotency key was used with a different payload (HTTP 422).
    #[error("the idempotency key was already used with a different payload")]
    PayloadMismatch,
    /// The caller's configuration is older than the stored one; reload it
    /// and retry.
    #[error("stale configuration of the professional (version {expected}, current {current})")]
    StaleConfiguration {
        /// The version the caller read.
        expected: u64,
        /// The stored version.
        current: u64,
    },
    /// The configuration of the business is not the one the change was based
    /// on: somebody else changed it meanwhile. Nothing was written.
    #[error("the configuration of the business has changed")]
    StaleVersion,
    /// The professional would perform a service the business does not have.
    #[error("unknown service of a professional")]
    UnknownService,
    /// The change goes beyond what a business may store.
    #[error("limit exceeded: {0}")]
    LimitExceeded(#[from] LimitError),
    /// The tenant, professional or appointment does not exist.
    #[error("not found")]
    NotFound,
    /// The appointment is cancelled and cannot be rescheduled.
    #[error("the appointment is not active")]
    NotActive,
    /// The customer can no longer cancel or move the booking: its start is
    /// closer than the minimum notice.
    #[error("the minimum notice to change the booking has passed")]
    NoticeTooShort,
    /// The phone already holds the maximum number of future active bookings.
    #[error("the phone already holds the maximum number of active bookings")]
    PhoneLimitReached,
    /// The slug belongs to another business, or the business already has a
    /// different one.
    #[error("the slug is not available")]
    SlugTaken,
    /// The business has an owner already. There is one at most.
    #[error("the business already has an owner")]
    OwnerExists,
    /// The email is a member of the business already.
    #[error("the email is already a member of the business")]
    AlreadyMember,
    /// The change to the members of the business is refused.
    #[error("change to the members refused: {0}")]
    Team(TeamError),
    /// The ownership of the business does not change hands.
    #[error("transfer of the ownership refused: {0}")]
    Ownership(OwnershipError),
    /// The range to block overlaps active appointments; move or cancel them.
    #[error("the range overlaps {} active appointment(s)", .0.len())]
    BlockConflict(Vec<ConflictingAppointment>),
    /// Concurrent writers kept changing the agenda: the block merge gave up
    /// after `attempts` attempts.
    #[error("block merge gave up after {attempts} attempts")]
    Contention {
        /// How many attempts were made.
        attempts: u32,
    },
    /// The request is malformed (for example no candidates).
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    /// A stored row violates a domain invariant.
    #[error("corrupt stored data: {0}")]
    Corrupt(String),
    /// The database cannot answer right now: no free connection, a lock held
    /// too long or a lost connection. Trying again later can work.
    #[error("storage temporarily unavailable: {0}")]
    Unavailable(String),
    /// The database was lost while it committed: the change may or may not be
    /// stored. Repeating a command is safe only with its idempotency key.
    #[error("unknown outcome of the commit: {0}")]
    OutcomeUnknown(String),
    /// The database failed. The message never includes connection details.
    #[error("storage backend failure: {0}")]
    Backend(String),
}

/// What other changes can fail with too keeps its own error.
impl From<TeamError> for StorageError {
    fn from(error: TeamError) -> Self {
        match error {
            TeamError::StaleVersion => Self::StaleVersion,
            TeamError::AlreadyMember => Self::AlreadyMember,
            TeamError::Limit(limit) => Self::LimitExceeded(limit),
            other => Self::Team(other),
        }
    }
}

/// As above.
impl From<OwnershipError> for StorageError {
    fn from(error: OwnershipError) -> Self {
        match error {
            OwnershipError::Limit(limit) => Self::LimitExceeded(limit),
            other => Self::Ownership(other),
        }
    }
}

/// Appointment commands. Every command runs in one transaction.
pub trait BookingStore: Send + Sync {
    /// Books the first candidate that accepts the start.
    ///
    /// # Errors
    /// [`StorageError::Rejected`] (including [`Rejection::Taken`]),
    /// [`StorageError::PhoneLimitReached`], [`StorageError::PayloadMismatch`],
    /// [`StorageError::StaleConfiguration`], [`StorageError::NotFound`] or a
    /// backend failure; nothing is stored then, except perhaps after
    /// [`StorageError::OutcomeUnknown`], which any command or write can return.
    fn book(
        &self,
        request: BookRequest,
    ) -> impl Future<Output = Result<CommandOutcome, StorageError>> + Send;

    /// Moves an appointment atomically; on a failure with a known outcome the
    /// original stays.
    ///
    /// # Errors
    /// As [`BookingStore::book`], plus [`StorageError::NotActive`] and
    /// [`StorageError::NoticeTooShort`].
    fn reschedule(
        &self,
        request: RescheduleRequest,
    ) -> impl Future<Output = Result<CommandOutcome, StorageError>> + Send;

    /// Cancels an appointment; an already cancelled one succeeds unchanged.
    ///
    /// # Errors
    /// [`StorageError::NotFound`], [`StorageError::NoticeTooShort`],
    /// [`StorageError::PayloadMismatch`] or a backend failure.
    fn cancel(
        &self,
        request: CancelRequest,
    ) -> impl Future<Output = Result<CommandOutcome, StorageError>> + Send;
}

/// Block commands.
pub trait BlockStore: Send + Sync {
    /// Creates a block, merging it with overlapping blocks of the same
    /// professional. Serialized per professional; bounded retries on a lost
    /// race.
    ///
    /// # Errors
    /// [`StorageError::BlockConflict`] immediately when an active appointment
    /// overlaps, [`StorageError::Contention`] when the retries are exhausted,
    /// [`StorageError::NotFound`] or a backend failure.
    fn create_block(
        &self,
        request: BlockRequest,
    ) -> impl Future<Output = Result<BlockOutcome, StorageError>> + Send;
}

/// Reads of the agenda.
pub trait AgendaReader: Send + Sync {
    /// Loads the active appointments and blocks of a professional whose
    /// blocked range intersects `window` (`start < window.end AND
    /// blocked_until > window.start`). Build `window` as documented on
    /// [`ProfessionalAgenda`]. May read slightly stale data.
    ///
    /// # Errors
    /// [`StorageError::Corrupt`] or a backend failure.
    fn load_agenda(
        &self,
        tenant: TenantId,
        staff: StaffId,
        window: TimeRange,
    ) -> impl Future<Output = Result<LoadedAgenda, StorageError>> + Send;
}

/// The minimum tenant and staff records the agenda needs for its foreign
/// keys and for configuration versioning.
pub trait StaffRegistry: Send + Sync {
    /// Registers a tenant.
    ///
    /// # Errors
    /// A backend failure (for example the tenant already exists).
    fn create_tenant(
        &self,
        tenant: TenantId,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    /// Registers a professional with configuration version `0`.
    ///
    /// # Errors
    /// [`StorageError::NotFound`] for an unknown tenant, or a backend failure.
    fn create_staff(
        &self,
        tenant: TenantId,
        staff: StaffId,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    /// The stored configuration version of a professional.
    ///
    /// # Errors
    /// [`StorageError::NotFound`] or a backend failure.
    fn config_version(
        &self,
        tenant: TenantId,
        staff: StaffId,
    ) -> impl Future<Output = Result<u64, StorageError>> + Send;

    /// Records a configuration change (schedule, service, policy) and returns
    /// the new version. Takes the lock the booking transactions share.
    ///
    /// # Errors
    /// [`StorageError::NotFound`] or a backend failure.
    fn bump_config_version(
        &self,
        tenant: TenantId,
        staff: StaffId,
    ) -> impl Future<Output = Result<u64, StorageError>> + Send;
}

#[cfg(test)]
mod tests;
