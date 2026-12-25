//! What the panel reads and changes of the configuration of a business, and
//! the limits of what it may store.
//!
//! The limits hold for what is written from the panel. What was stored before
//! they existed still loads and works.

#[cfg(test)]
mod tests;

use jiff::civil::Date;
use jiff::{SignedDuration, Timestamp};

use crate::business::{Business, Professional, Service};
use crate::days_off::{DayOff, DayRange};
use crate::ids::DayOffId;
use crate::schedule::WeeklySchedule;

/// The longest service, without its buffer.
pub const MAX_SERVICE_DURATION: SignedDuration = SignedDuration::from_hours(12);
/// The longest buffer after a service.
pub const MAX_SERVICE_BUFFER: SignedDuration = SignedDuration::from_hours(4);
/// The highest price, in minor units of the currency of the business.
pub const MAX_PRICE_MINOR: u32 = 10_000_000;
/// The most intervals one weekday may have, in the opening hours or in the
/// shifts of a professional.
pub const MAX_INTERVALS_PER_DAY: usize = 6;
/// The most days one day off may last: a whole leap year.
pub const MAX_DAYS_PER_DAY_OFF: i32 = 366;
/// How many days ahead a day off may end: about five years.
pub const MAX_DAYS_OFF_AHEAD: i32 = 1_830;

/// What a business may have a limited number of. Services and professionals
/// are never deleted, so the inactive ones count too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Collection {
    /// Services, active or not.
    Services,
    /// Professionals, active or not.
    Professionals,
    /// Days off that have not ended, of the business and of everybody in it.
    DaysOff,
    /// Members, the owner too.
    Members,
}

impl Collection {
    /// The most there may be.
    #[must_use]
    pub const fn max(self) -> usize {
        match self {
            Self::Services | Self::Members => 200,
            Self::Professionals => 100,
            Self::DaysOff => 500,
        }
    }

    /// Whether another one fits beside those `stored`.
    ///
    /// # Errors
    /// [`LimitError::Full`].
    pub const fn check_another(self, stored: usize) -> Result<(), LimitError> {
        if stored < self.max() {
            Ok(())
        } else {
            Err(LimitError::Full(self))
        }
    }
}

/// A change that goes beyond what a business may store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LimitError {
    /// See [`MAX_SERVICE_DURATION`].
    #[error("the service is too long")]
    DurationTooLong,
    /// See [`MAX_SERVICE_BUFFER`].
    #[error("the buffer after the service is too long")]
    BufferTooLong,
    /// See [`MAX_PRICE_MINOR`].
    #[error("the price is too high")]
    PriceTooHigh,
    /// See [`MAX_INTERVALS_PER_DAY`].
    #[error("a weekday has too many intervals")]
    TooManyIntervals,
    /// See [`MAX_DAYS_PER_DAY_OFF`].
    #[error("the day off has too many days")]
    DayOffTooLong,
    /// The last day has passed already.
    #[error("the day off is in the past")]
    DayOffEnded,
    /// See [`MAX_DAYS_OFF_AHEAD`].
    #[error("the day off is too far ahead")]
    DayOffTooFarAhead,
    /// See [`MIN_SLOT_STEP`](crate::MIN_SLOT_STEP) and
    /// [`MAX_SLOT_STEP`](crate::MAX_SLOT_STEP).
    #[error("the slot step is too short or too long")]
    SlotStepOutOfRange,
    /// See [`MAX_ADVANCE`](crate::MAX_ADVANCE).
    #[error("bookings are taken too far ahead")]
    AdvanceTooLong,
    /// See [`MAX_NOTICE`](crate::MAX_NOTICE).
    #[error("the notice to change a booking is too long")]
    NoticeTooLong,
    /// See [`MAX_ACTIVE_PER_PHONE`](crate::MAX_ACTIVE_PER_PHONE).
    #[error("one phone may hold too many bookings")]
    PhoneLimitTooHigh,
    /// See [`Collection::max`].
    #[error("the business has the maximum number of {0:?} already")]
    Full(Collection),
}

/// One change to the configuration of a business.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigurationChange {
    /// Stores a new service.
    AddService(Service),
    /// Replaces everything about a service.
    ReplaceService(Service),
    /// Registers and configures a new professional.
    AddProfessional(Professional),
    /// Replaces everything about a professional.
    ReplaceProfessional(Professional),
    /// Replaces the opening hours.
    ReplaceHours(WeeklySchedule),
    /// Stores a new day off.
    AddDayOff {
        /// The day off.
        day_off: DayOff,
        /// The current instant.
        now: Timestamp,
    },
    /// Deletes a day off.
    RemoveDayOff(DayOffId),
}

impl ConfigurationChange {
    /// Checks every limit that depends only on the change itself.
    ///
    /// # Errors
    /// [`LimitError`].
    pub fn check(&self) -> Result<(), LimitError> {
        match self {
            Self::AddService(service) | Self::ReplaceService(service) => check_service(service),
            Self::AddProfessional(professional) | Self::ReplaceProfessional(professional) => {
                check_schedule(&professional.shifts)
            }
            Self::ReplaceHours(hours) => check_schedule(hours),
            Self::AddDayOff { day_off, .. } => within(
                day_off.days.days() <= MAX_DAYS_PER_DAY_OFF,
                LimitError::DayOffTooLong,
            ),
            Self::RemoveDayOff(_) => Ok(()),
        }
    }
}

pub(crate) fn within(limit: bool, error: LimitError) -> Result<(), LimitError> {
    if limit { Ok(()) } else { Err(error) }
}

fn check_service(service: &Service) -> Result<(), LimitError> {
    let timing = &service.timing;
    within(
        timing.duration() <= MAX_SERVICE_DURATION,
        LimitError::DurationTooLong,
    )?;
    within(
        timing.buffer_after() <= MAX_SERVICE_BUFFER,
        LimitError::BufferTooLong,
    )?;
    within(
        service.price_minor <= MAX_PRICE_MINOR,
        LimitError::PriceTooHigh,
    )
}

fn check_schedule(schedule: &WeeklySchedule) -> Result<(), LimitError> {
    within(
        schedule.busiest_day() <= MAX_INTERVALS_PER_DAY,
        LimitError::TooManyIntervals,
    )
}

/// Whether a new day off of `days` makes sense on `today`. It may have begun
/// already: somebody fell ill yesterday.
///
/// # Errors
/// [`LimitError::DayOffEnded`] or [`LimitError::DayOffTooFarAhead`].
pub fn check_day_off_dates(days: &DayRange, today: Date) -> Result<(), LimitError> {
    within(days.last() >= today, LimitError::DayOffEnded)?;
    within(
        (days.last() - today).get_days() <= MAX_DAYS_OFF_AHEAD,
        LimitError::DayOffTooFarAhead,
    )
}

/// The outcome of a [`ConfigurationChange`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConfigurationSaved {
    /// The new version of the configuration.
    pub version: u64,
    /// The active appointments that have not begun and fall on the day off
    /// just stored. They stay as they are. 0 for every other change.
    pub affected_appointments: u64,
}

/// The configuration of a business as its panel sees it, read at one instant.
#[derive(Debug, Clone, PartialEq)]
pub struct Configuration {
    /// What [`crate::ConfigurationStore::change_configuration`] is based on.
    pub version: u64,
    /// Settings, services and professionals.
    pub business: Business,
    /// Every stored day off, by its first day. Some may have ended.
    pub days_off: Vec<DayOff>,
}

impl Configuration {
    /// The days off that have not ended at `now`.
    pub fn pending_days_off(&self, now: Timestamp) -> impl Iterator<Item = &DayOff> {
        let today = self.business.settings.time_zone.date_of(now);
        self.days_off
            .iter()
            .filter(move |day_off| day_off.days.last() >= today)
    }
}
