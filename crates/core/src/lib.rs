//! # tempro-core
//!
//! The pure domain of tempro. This crate must stay free of IO, async runtimes,
//! HTTP frameworks and database drivers: adapters live in other crates and
//! depend on this one, never the other way around (hexagonal architecture).
//!
//! ## Time handling
//!
//! All temporal logic uses [`jiff`]. It was chosen over `chrono` + `chrono-tz`
//! because it ships a single, coherent API for absolute instants
//! ([`jiff::Timestamp`]), civil (wall-clock) values ([`jiff::civil`]) and
//! IANA time zones with correct DST disambiguation, which is exactly what
//! booking logic needs (a salon's opening hours are civil times in the
//! salon's time zone, bookings are absolute instants). It performs no IO at
//! runtime beyond reading the time zone database, which can be bundled.

#![warn(missing_docs)]

pub mod appointment;
pub mod availability;
pub mod booking;
pub mod booking_email;
pub mod business;
pub mod configuration;
pub mod customer;
pub mod days_off;
pub mod email_preferences;
mod hex;
pub mod ids;
pub mod job;
pub mod manage_token;
pub mod member;
pub mod ownership;
pub mod ports;
pub mod schedule;
pub mod settings;
pub mod sign_in;
pub mod system;
pub mod team;
mod text;
pub mod throttle;
pub mod time_range;

pub use appointment::{Appointment, AppointmentError};
pub use availability::{
    AnyProfessionalError, BookableDay, BookingPolicy, BufferPolicy, BusinessCalendar, Candidate,
    DayOpenings, OpenSlot, ProfessionalAgenda, Rejection, RuleError, ServiceTiming,
    any_professional_slots, openings,
};
pub use booking::{
    BookedService, BookingDetails, BookingRecord, BookingSource, CustomerPolicy,
    CustomerPolicyError, DEFAULT_MAX_ACTIVE_PER_PHONE, Price, book_payload_hash,
    cancel_payload_hash, reschedule_payload_hash,
};
pub use booking_email::{
    BOOKING_ID_FIELD, BookingChange, BookingEmail, EmailSkip, NEWS_LIMIT, NEWS_PERIOD,
    REMINDER_MIN_NOTICE, REMINDER_TOLERANCE, reminder_job,
};
pub use business::{
    Business, BusinessError, BusinessSettings, BusinessTimeZone, Currency, DisplayName, Locale,
    Professional, Service, Slug, StaffMember,
};
pub use configuration::{
    Collection, Configuration, ConfigurationChange, ConfigurationSaved, LimitError,
    MAX_DAYS_OFF_AHEAD, MAX_DAYS_PER_DAY_OFF, MAX_INTERVALS_PER_DAY, MAX_PRICE_MINOR,
    MAX_SERVICE_BUFFER, MAX_SERVICE_DURATION, check_day_off_dates,
};
pub use customer::{Customer, CustomerError, CustomerName, EmailAddress, PhoneNumber};
pub use days_off::{DayOff, DayOffError, DayOffReason, DayRange};
pub use email_preferences::{EmailPreferences, EmailPreferencesError, ReminderLead};
pub use ids::{
    AppointmentId, BlockId, BookingId, DayOffId, IdempotencyKey, JobId, ServiceId, SignInId,
    StaffId, TenantId, TransferId, UserId,
};
pub use job::{
    ClaimedJob, JobClaim, JobError, JobErrorCode, JobKind, JobPayload, MAX_JOB_NAME_LEN, NewJob,
    RetryPolicy, RetryPolicyError, StoredPayload,
};
pub use manage_token::{MANAGE_TOKEN_GRACE, ManageToken, ManageTokenHash, manage_token_expiry};
pub use member::{MemberEmail, Membership, NewMember, Permission, Role, UnknownRole};
pub use ownership::{
    FORGET_TRANSFER, Handover, OpenTransfer, Ownership, OwnershipEmail, OwnershipError,
    OwnershipOffer, PreviousOwner, TRANSFER_FIELD, TRANSFER_KEPT, TRANSFER_KEPT_MAX, TRANSFER_TTL,
    TransferParties, forget_job, forget_later, handover_jobs, offer_jobs,
};
pub use ports::{
    AcceptOwnership, AgendaReader, AppointmentView, BlockOutcome, BlockRequest, BlockStore,
    BookRequest, BookingDirectory, BookingEmailStore, BookingLinks, BookingStore,
    BusinessConfigStore, BusinessDirectory, Caller, CancelRequest, ClaimRequest, ClaimedJobs,
    CodeEmail, CodeOutcome, CodeRequest, CodeToIssue, CommandOutcome, ConfigurationStore,
    ConflictingAppointment, DeliveryError, DeliveryFuture, EmailDecision, EmailMessage,
    EmailRequest, EmailSender, EntryStatus, ForgetTransfer, HandOverOwnership, HumanVerifier,
    IDEMPOTENCY_TTL, IdempotencyRequest, JobQueue, LiveSession, LoadedAgenda, MemberStore,
    OfferOwnership, OpenedSession, Operation, OwnershipNotice, OwnershipNoticeRequest,
    OwnershipStore, PayloadHash, RescheduleRequest, Settlement, SignIn, SignInStore, StaffConfig,
    StaffRegistry, StorageError, StorageHealth, Verification, VerificationError,
    VerificationFuture, VerificationToken,
};
pub use schedule::{DailyInterval, ScheduleError, WeeklySchedule};
pub use settings::{
    MAX_ACTIVE_PER_PHONE, MAX_ADVANCE, MAX_NOTICE, MAX_SLOT_STEP, MIN_SLOT_STEP, SettingsChange,
};
pub use sign_in::{
    CODE_LIMITS, CODE_TTL, CodeHash, CodeSlot, CodeVerdict, DEVICE_TTL, DeviceToken, MAX_DEVICES,
    MAX_WRONG_CODES, PendingCode, RECENT_SIGN_IN, SESSION_IDLE, SESSION_MAX, SESSION_TOUCH,
    SIGN_IN_CODE, SIGN_IN_FIELD, SecretHash, SessionTimes, SessionToken, SignInChallenge,
    SignInCode, code_wait, is_recent_sign_in, sign_in_job,
};
pub use system::{Clock, Entropy, EntropyError};
pub use team::{Team, TeamChange, TeamError, TeamMember};
pub use throttle::Throttle;
pub use time_range::{TimeRange, TimeRangeError};
