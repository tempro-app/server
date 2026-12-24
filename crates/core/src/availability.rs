//! Availability: which starts a professional can take for a service on a
//! given day, and whether one particular start can be booked.
//!
//! Everything here is pure. A [`BookableDay`] is prepared once per
//! professional and date from the [`BusinessCalendar`] and the professional's
//! [`ProfessionalAgenda`]; it then answers two questions with **the same
//! predicates**:
//!
//! - [`BookableDay::available_starts`]: the starts to show to a customer.
//! - [`BookableDay::check_start`]: whether the booking command may book one
//!   start, and the [`Appointment`] to persist (or the [`Rejection`] reason).
//!
//! [`any_professional_slots`] combines several professionals for the
//! "any professional" option.
//!
//! # Rules
//!
//! A start `s` for a service of duration `d` and buffer `b` is accepted iff:
//!
//! 1. **Booking window:** `now + min_advance <= s <= now + max_advance`
//!    (both bounds inclusive).
//! 2. **Working time:** the service `[s, s + d)` lies inside one *working
//!    range*: a maximal continuous stretch of time where both the business
//!    and the professional work, minus the professional's blocks (breaks,
//!    errands). There is none on a day off of either. Touching intervals
//!    (`a.end == b.start`) form one range, so a service may span them.
//! 3. **Buffer:** the blocked range is always the full `[s, s + d + b)`.
//!    With [`BufferPolicy::WithinWorkingHours`] it must also end inside that
//!    working range. With [`BufferPolicy::MayExceedClosing`] the buffer may
//!    run past the end of the working range into time nobody works
//!    (closing time, the end of a shift, a break), but never into a block
//!    (rule 5).
//! 4. **Grid:** `s = anchor + k * step` for some `k >= 0` (see below), and
//!    `s` is a whole minute (an anchor resolved with a UTC offset that has
//!    seconds puts every grid point off whole minutes, so nothing is offered).
//! 5. **Free:** the blocked range overlaps no block and the blocked range of
//!    no existing appointment (each with its own snapshot, never the current
//!    service settings).
//!
//! The accepted start becomes an [`Appointment`] whose blocked range is
//! exactly the one checked in rule 5. That blocked range is what storage
//! persists and guards (see [`Appointment::conflicts_with`]); blocks share
//! the guard, so rule 5 is what storage enforces too. The blocked range never
//! depends on the schedule, so it never shrinks when schedules or blocks
//! change later.
//!
//! # The grid is presentation only
//!
//! Starts are offered every `step` in **absolute** time from the **anchor**:
//! the first opening instant of the business on that date, day off or not. The
//! anchor depends only on the opening hours, so all professionals share one grid, and it keeps
//! starts on the opening hours (09:00, 09:15, ...). Busy items do not move
//! the grid. Absolute spacing never produces duplicated or missing starts on
//! DST days; when the business opens before a DST transition, wall-clock
//! starts after it shift by the offset change modulo the step.
//!
//! The grid **does not** protect against double booking: a schedule or policy
//! change moves it, and different services interleave on it. Double booking
//! is prevented only by the overlap guard on blocked ranges, which storage
//! enforces transactionally, independent of any grid.
//!
//! # Limitations
//!
//! Working intervals end at 23:59 at the latest (see [`crate::schedule`]),
//! so there are no overnight shifts.

mod any_professional;
mod openings;
mod rules;

use jiff::civil::{Date, Time};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};

use crate::appointment::Appointment;
use crate::days_off::DayRange;
use crate::schedule::{ScheduleError, WeeklySchedule, resolve};
use crate::time_range::TimeRange;

/// Upper bound on the starts of one day: working ranges lie within one civil
/// date (at most 25 hours, on a DST day) and the step is at least one minute.
/// It keeps the walk over starts finite whatever its stop condition does.
const MAX_STARTS_PER_DAY: usize = 25 * 60;

pub use any_professional::{AnyProfessionalError, Candidate, OpenSlot, any_professional_slots};
pub use openings::{DayOpenings, openings};
pub use rules::{BookingPolicy, BufferPolicy, RuleError, ServiceTiming};

/// What a business contributes to availability: its time zone, opening hours
/// and booking policy.
#[derive(Debug, Clone, PartialEq)]
pub struct BusinessCalendar {
    /// Time zone in which every schedule of the business is interpreted.
    pub time_zone: TimeZone,
    /// When the business is open.
    pub opening_hours: WeeklySchedule,
    /// How the business accepts bookings.
    pub policy: BookingPolicy,
    /// Days on which the business is closed whatever its opening hours, in any
    /// order. They may overlap.
    pub closed_days: Vec<DayRange>,
}

impl BusinessCalendar {
    /// The civil date of `instant` in the business time zone: the date whose
    /// [`BookableDay`] validates a booking starting at `instant`.
    #[must_use]
    pub fn date_of(&self, instant: Timestamp) -> Date {
        self.time_zone.to_datetime(instant).date()
    }

    /// The query window for booking `service` on any date from `first` to
    /// `last` (inclusive): their calendar days in the business time zone plus
    /// the reach of the service past the end of the last one. Load every
    /// active item intersecting it (see [`ProfessionalAgenda::appointments`]).
    ///
    /// # Errors
    /// [`ScheduleError::Unresolvable`] when a date cannot be resolved or
    /// `last` is before `first`.
    pub fn agenda_window(
        &self,
        first: Date,
        last: Date,
        service: &ServiceTiming,
    ) -> Result<TimeRange, ScheduleError> {
        let (start, _) = calendar_day(first, &self.time_zone)?;
        let (_, end) = calendar_day(last, &self.time_zone)?;
        let reach = service.duration().saturating_add(service.buffer_after());
        TimeRange::new(start, add_or_max(end, reach)).map_err(|err| ScheduleError::Unresolvable {
            date: first,
            reason: err.to_string(),
        })
    }
}

/// What a professional contributes to availability.
#[derive(Debug, Clone, Copy)]
pub struct ProfessionalAgenda<'a> {
    /// When the professional works, interpreted in the business time zone.
    pub schedule: &'a WeeklySchedule,
    /// Days on which the professional does not work whatever the schedule, in
    /// any order. They may overlap.
    pub days_off: &'a [DayRange],
    /// The professional's active appointments (cancelled ones excluded), in
    /// any order. Every appointment is busy time, whatever its date.
    ///
    /// Callers must pass every active appointment **and** block whose stored
    /// interval intersects the query window `[window_start, window_end)`:
    /// the union of the date's calendar day in the business time zone (so
    /// the load ranking sees appointments outside the working time) and the
    /// span from its first working instant to its last working instant
    /// plus the longest service duration plus buffer the query can book.
    /// Load them by interval intersection (`start < window_end AND
    /// blocked_until > window_start`, which also catches long items started
    /// days earlier), never by a fixed set of neighbouring days: a missing
    /// item would offer starts the storage guard then rejects.
    pub appointments: &'a [Appointment],
    /// Blocks and breaks: time removed from the working time.
    /// Any order, may overlap. Loaded like `appointments`.
    pub blocks: &'a [TimeRange],
}

/// Why a start cannot be booked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
pub enum Rejection {
    /// The start is earlier than `now + min_advance`.
    #[error("the start is too soon")]
    TooSoon,
    /// The start is later than `now + max_advance`.
    #[error("the start is too far ahead")]
    TooFarAhead,
    /// The service does not fit in one working range (closed, off duty,
    /// blocked, or another date).
    #[error("the service does not fit in working hours")]
    OutsideWorkingHours,
    /// The buffer does not fit in working time
    /// ([`BufferPolicy::WithinWorkingHours`]), or it would end past the last
    /// representable instant.
    #[error("the buffer after the service does not fit in working hours")]
    BufferOutsideWorkingHours,
    /// The start is not on the day's grid, or is not a whole minute.
    #[error("the start is not on the booking grid")]
    OffGrid,
    /// The blocked range overlaps an existing appointment, or the buffer
    /// overlaps a block ([`BufferPolicy::MayExceedClosing`]).
    #[error("the time is already taken")]
    Taken,
}

/// One professional's availability on one date, ready to be queried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookableDay {
    policy: BookingPolicy,
    anchor: Option<Timestamp>,
    working: Vec<TimeRange>,
    busy: Vec<TimeRange>,
    booked_time: SignedDuration,
}

impl BookableDay {
    /// Prepares the availability of the professional on `date` (a civil date
    /// in the business time zone).
    ///
    /// # Errors
    /// [`ScheduleError::Unresolvable`] when `date` cannot be resolved.
    pub fn new(
        calendar: &BusinessCalendar,
        agenda: &ProfessionalAgenda<'_>,
        date: Date,
    ) -> Result<Self, ScheduleError> {
        let time_zone = &calendar.time_zone;
        let opening = calendar.opening_hours.working_ranges(date, time_zone)?;
        let shifts = agenda.schedule.working_ranges(date, time_zone)?;
        let mut days_off = calendar.closed_days.iter().chain(agenda.days_off);
        let working = if days_off.any(|days| days.contains(date)) {
            Vec::new()
        } else {
            subtract(
                &normalize(
                    opening
                        .iter()
                        .flat_map(|o| shifts.iter().filter_map(|s| o.intersection(s)))
                        .collect(),
                ),
                &normalize(agenda.blocks.to_vec()),
            )
        };
        // Blocks are occupied time stored in the same guarded table as
        // appointments: no blocked range may overlap them.
        let busy = normalize(
            agenda
                .appointments
                .iter()
                .map(Appointment::blocked_range)
                .chain(agenda.blocks.iter().copied())
                .collect(),
        );
        let (day_start, day_end) = calendar_day(date, time_zone)?;
        let booked_time = agenda
            .appointments
            .iter()
            .map(|a| {
                let service = a.service_range();
                let (start, end) = (service.start().max(day_start), service.end().min(day_end));
                end.duration_since(start).max(SignedDuration::ZERO)
            })
            .fold(SignedDuration::ZERO, SignedDuration::saturating_add);
        Ok(Self {
            policy: calendar.policy,
            anchor: opening.first().map(TimeRange::start),
            working,
            busy,
            booked_time,
        })
    }

    /// Service time already booked on the date (the calendar day in the
    /// business time zone, 23 or 25 hours on DST days), whatever the current
    /// working time: the load used to rank professionals.
    #[must_use]
    pub const fn booked_time(&self) -> SignedDuration {
        self.booked_time
    }

    /// Every start of `service` accepted by [`BookableDay::check_start`], in
    /// strictly increasing order.
    #[must_use]
    pub fn available_starts(&self, service: &ServiceTiming, now: Timestamp) -> Vec<Timestamp> {
        let (Some(anchor), Some(last)) = (self.anchor, self.working.last()) else {
            return Vec::new();
        };
        let (step, last_end) = (self.policy.step(), last.end());
        // A start is only possible while the service still ends by the close
        // of the last working range; past that, no later start fits either.
        core::iter::successors(Some(anchor), |start| start.checked_add(step).ok())
            .take(MAX_STARTS_PER_DAY)
            .take_while(|&start| {
                start
                    .checked_add(service.duration())
                    .is_ok_and(|end| end <= last_end)
            })
            .filter(|&start| self.check_start(service, now, start).is_ok())
            .collect()
    }

    /// Validates booking `service` at `start`, returning the appointment to
    /// persist. This is the check the booking command runs again inside its
    /// transaction, with the current schedules, appointments and blocks.
    ///
    /// # Errors
    /// The first [`Rejection`] that applies, in the order of the variants.
    pub fn check_start(
        &self,
        service: &ServiceTiming,
        now: Timestamp,
        start: Timestamp,
    ) -> Result<Appointment, Rejection> {
        if start < add_or_max(now, self.policy.min_advance()) {
            return Err(Rejection::TooSoon);
        }
        if start > add_or_max(now, self.policy.max_advance()) {
            return Err(Rejection::TooFarAhead);
        }
        let service_range = start
            .checked_add(service.duration())
            .ok()
            .and_then(|end| TimeRange::new(start, end).ok())
            .ok_or(Rejection::OutsideWorkingHours)?;
        let working = self
            .working_range_covering(&service_range)
            .ok_or(Rejection::OutsideWorkingHours)?;
        let blocked_until = service_range
            .end()
            .checked_add(service.buffer_after())
            .map_err(|_| Rejection::BufferOutsideWorkingHours)?;
        if self.policy.buffer_policy() == BufferPolicy::WithinWorkingHours
            && blocked_until > working.end()
        {
            return Err(Rejection::BufferOutsideWorkingHours);
        }
        if !self.is_on_grid(start) {
            return Err(Rejection::OffGrid);
        }
        // Duration and buffer are whole minutes, so this only fails when the
        // start has seconds: a grid anchored on an opening instant resolved
        // with a seconds UTC offset. Such starts are not on the whole-minute
        // grid, and no appointment that storage could reload exists for them.
        let appointment =
            Appointment::new(service_range, blocked_until).map_err(|_| Rejection::OffGrid)?;
        if !is_free(&self.busy, &appointment.blocked_range()) {
            return Err(Rejection::Taken);
        }
        Ok(appointment)
    }

    /// The working range containing all of `range`, if any.
    fn working_range_covering(&self, range: &TimeRange) -> Option<TimeRange> {
        let candidate = self.working.partition_point(|w| w.end() <= range.start());
        self.working
            .get(candidate)
            .filter(|w| w.covers(range))
            .copied()
    }

    /// Whether `start` is `anchor + k * step`. Only called for starts inside
    /// working time, which never begins before the anchor, so `k >= 0`.
    fn is_on_grid(&self, start: Timestamp) -> bool {
        self.anchor.is_some_and(|anchor| {
            start.duration_since(anchor).as_nanos() % self.policy.step().as_nanos() == 0
        })
    }
}

/// Whether `range` overlaps none of the sorted, disjoint `busy` ranges.
fn is_free(busy: &[TimeRange], range: &TimeRange) -> bool {
    let first_not_before = busy.partition_point(|b| b.end() <= range.start());
    busy.get(first_not_before)
        .is_none_or(|b| !b.overlaps(range))
}

/// Sorts `ranges` and joins the ones that overlap or touch.
fn normalize(mut ranges: Vec<TimeRange>) -> Vec<TimeRange> {
    ranges.sort_unstable_by_key(TimeRange::start);
    let mut joined: Vec<TimeRange> = Vec::with_capacity(ranges.len());
    for range in ranges {
        if let Some(last) = joined.last_mut()
            && let Some(span) = last.contiguous_union(&range)
        {
            *last = span;
        } else {
            joined.push(range);
        }
    }
    joined
}

/// The parts of the sorted, disjoint `ranges` not covered by the sorted,
/// disjoint `holes`.
fn subtract(ranges: &[TimeRange], holes: &[TimeRange]) -> Vec<TimeRange> {
    let mut kept = Vec::with_capacity(ranges.len());
    for range in ranges {
        let mut cursor = range.start();
        for hole in holes.iter().filter(|h| h.overlaps(range)) {
            kept.extend(TimeRange::new(cursor, hole.start()).ok());
            cursor = cursor.max(hole.end());
        }
        kept.extend(TimeRange::new(cursor, range.end()).ok());
    }
    kept
}

/// The bounds of `[midnight of date, midnight of the next date)` in
/// `time_zone`. A next date beyond the supported range ends the day at
/// [`Timestamp::MAX`].
pub(crate) fn calendar_day(
    date: Date,
    time_zone: &TimeZone,
) -> Result<(Timestamp, Timestamp), ScheduleError> {
    let start = resolve(time_zone, date, Time::midnight())?;
    let end = date
        .tomorrow()
        .ok()
        .and_then(|next| resolve(time_zone, next, Time::midnight()).ok())
        .unwrap_or(Timestamp::MAX);
    Ok((start, end))
}

/// `instant + duration` for a non-negative `duration`, clamped to [`Timestamp::MAX`].
fn add_or_max(instant: Timestamp, duration: SignedDuration) -> Timestamp {
    instant.checked_add(duration).unwrap_or(Timestamp::MAX)
}

#[cfg(test)]
mod days_off;
#[cfg(test)]
mod properties;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;
