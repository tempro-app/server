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
pub mod ids;
pub mod ports;
pub mod schedule;
pub mod time_range;

pub use appointment::{Appointment, AppointmentError};
pub use availability::{
    AnyProfessionalError, BookableDay, BookingPolicy, BufferPolicy, BusinessCalendar, Candidate,
    OpenSlot, ProfessionalAgenda, Rejection, RuleError, ServiceTiming, any_professional_slots,
};
pub use ids::{AppointmentId, BlockId, BookingId, IdempotencyKey, StaffId, TenantId, UserId};
pub use ports::{
    AgendaReader, AppointmentView, BlockOutcome, BlockRequest, BlockStore, BookRequest,
    BookingStore, Caller, CancelRequest, CommandOutcome, ConflictingAppointment, EntryStatus,
    IDEMPOTENCY_TTL, IdempotencyRequest, LoadedAgenda, Operation, PayloadHash, RescheduleRequest,
    StaffConfig, StaffRegistry, StorageError,
};
pub use schedule::{DailyInterval, ScheduleError, WeeklySchedule};
pub use time_range::{TimeRange, TimeRangeError};
