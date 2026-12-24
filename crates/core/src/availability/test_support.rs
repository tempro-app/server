//! Fixtures shared by the availability tests.

use jiff::civil::{Date, Time, Weekday, date, time};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};

use super::{
    BookableDay, BookingPolicy, BufferPolicy, BusinessCalendar, ProfessionalAgenda, Rejection,
    ServiceTiming,
};
use crate::appointment::Appointment;
use crate::days_off::DayRange;
use crate::schedule::{DailyInterval, WeeklySchedule};
use crate::time_range::TimeRange;

/// 2026-03-02 is a Monday; Madrid is UTC+1 that day.
pub(super) const MONDAY: Date = date(2026, 3, 2);
/// 2026-03-29 (Sunday): Madrid jumps from 02:00 CET to 03:00 CEST.
pub(super) const SPRING_FORWARD: Date = date(2026, 3, 29);
/// 2026-10-25 (Sunday): Madrid goes back from 03:00 CEST to 02:00 CET.
pub(super) const FALL_BACK: Date = date(2026, 10, 25);
/// One year: a booking window that never limits these tests.
pub(super) const A_YEAR: i64 = 525_600;

pub(super) fn madrid() -> TimeZone {
    TimeZone::get("Europe/Madrid").expect("bundled tzdb contains Europe/Madrid")
}

pub(super) fn hm(h: i8, m: i8) -> Time {
    time(h, m, 0, 0)
}

pub(super) fn mins(m: i64) -> SignedDuration {
    SignedDuration::from_mins(m)
}

pub(super) fn ts(s: &str) -> Timestamp {
    s.parse().expect("valid timestamp literal")
}

/// The instant of the wall-clock time `h:m` on `day` in Madrid.
pub(super) fn local(day: Date, h: i8, m: i8) -> Timestamp {
    madrid()
        .to_ambiguous_timestamp(day.to_datetime(hm(h, m)))
        .compatible()
        .expect("resolvable")
}

/// The instant of the wall-clock time `h:m` on [`MONDAY`] in Madrid.
pub(super) fn mon(h: i8, m: i8) -> Timestamp {
    local(MONDAY, h, m)
}

pub(super) fn mons(times: &[(i8, i8)]) -> Vec<Timestamp> {
    times.iter().map(|&(h, m)| mon(h, m)).collect()
}

pub(super) fn after(instant: Timestamp, minutes: i64) -> Timestamp {
    instant.checked_add(mins(minutes)).expect("in range")
}

pub(super) fn schedule(weekday: Weekday, intervals: &[(Time, Time)]) -> WeeklySchedule {
    let mut s = WeeklySchedule::new();
    for &(start, end) in intervals {
        let interval = DailyInterval::new(start, end).expect("valid interval literal");
        s.add_interval(weekday, interval).expect("no overlap");
    }
    s
}

pub(super) fn policy(step: i64, buffer_policy: BufferPolicy) -> BookingPolicy {
    BookingPolicy::new(mins(step), mins(0), mins(A_YEAR), buffer_policy).expect("valid policy")
}

pub(super) fn service(duration: i64, buffer: i64) -> ServiceTiming {
    ServiceTiming::new(mins(duration), mins(buffer)).expect("valid service")
}

/// An appointment of `duration` minutes at `start` keeping `buffer` minutes after it.
pub(super) fn appointment(start: Timestamp, duration: i64, buffer: i64) -> Appointment {
    let service = TimeRange::new(start, after(start, duration)).expect("positive duration literal");
    Appointment::new(service, after(start, duration + buffer)).expect("valid appointment")
}

pub(super) fn block(start: Timestamp, end: Timestamp) -> TimeRange {
    TimeRange::new(start, end).expect("valid block literal")
}

/// 15 minute grid, buffer may exceed closing, no closed days.
pub(super) fn calendar(time_zone: TimeZone, opening_hours: WeeklySchedule) -> BusinessCalendar {
    BusinessCalendar {
        time_zone,
        opening_hours,
        policy: policy(15, BufferPolicy::MayExceedClosing),
        closed_days: Vec::new(),
    }
}

/// Nothing but a schedule.
pub(super) const fn idle(schedule: &WeeklySchedule) -> ProfessionalAgenda<'_> {
    ProfessionalAgenda {
        schedule,
        days_off: &[],
        appointments: &[],
        blocks: &[],
    }
}

/// One professional on one day of a Madrid business, described as data.
#[derive(Debug, Clone)]
pub(super) struct Day {
    pub(super) date: Date,
    pub(super) calendar: BusinessCalendar,
    pub(super) shifts: WeeklySchedule,
    pub(super) appointments: Vec<Appointment>,
    pub(super) blocks: Vec<TimeRange>,
    pub(super) days_off: Vec<DayRange>,
}

impl Day {
    /// `opening` and `shifts` on `date`, 15 minute grid, buffer may exceed closing.
    pub(super) fn on(date: Date, opening: &[(Time, Time)], shifts: &[(Time, Time)]) -> Self {
        Self {
            date,
            calendar: calendar(madrid(), schedule(date.weekday(), opening)),
            shifts: schedule(date.weekday(), shifts),
            appointments: Vec::new(),
            blocks: Vec::new(),
            days_off: Vec::new(),
        }
    }

    /// Business and professional with the same hours on [`MONDAY`].
    pub(super) fn monday(hours: &[(Time, Time)]) -> Self {
        Self::on(MONDAY, hours, hours)
    }

    pub(super) fn step(mut self, step: i64) -> Self {
        let buffer_policy = self.calendar.policy.buffer_policy();
        self.calendar.policy = policy(step, buffer_policy);
        self
    }

    pub(super) fn buffer_policy(mut self, buffer_policy: BufferPolicy) -> Self {
        let step = self.calendar.policy.step().as_mins();
        self.calendar.policy = policy(step, buffer_policy);
        self
    }

    pub(super) fn window(mut self, min_advance: i64, max_advance: i64) -> Self {
        let p = self.calendar.policy;
        self.calendar.policy = BookingPolicy::new(
            p.step(),
            mins(min_advance),
            mins(max_advance),
            p.buffer_policy(),
        )
        .expect("valid window");
        self
    }

    pub(super) fn with_appointments(mut self, appointments: &[Appointment]) -> Self {
        self.appointments.extend_from_slice(appointments);
        self
    }

    pub(super) fn with_blocks(mut self, blocks: &[TimeRange]) -> Self {
        self.blocks.extend_from_slice(blocks);
        self
    }

    pub(super) fn agenda(&self) -> ProfessionalAgenda<'_> {
        ProfessionalAgenda {
            schedule: &self.shifts,
            days_off: &self.days_off,
            appointments: &self.appointments,
            blocks: &self.blocks,
        }
    }

    pub(super) fn bookable(&self) -> BookableDay {
        BookableDay::new(&self.calendar, &self.agenda(), self.date).expect("resolvable date")
    }

    /// Starts offered long before the day (the window never interferes).
    pub(super) fn starts(&self, service: &ServiceTiming) -> Vec<Timestamp> {
        self.starts_at(service, ts("2026-01-01T00:00:00Z"))
    }

    pub(super) fn starts_at(&self, service: &ServiceTiming, now: Timestamp) -> Vec<Timestamp> {
        self.bookable().available_starts(service, now)
    }

    pub(super) fn check(
        &self,
        service: &ServiceTiming,
        start: Timestamp,
    ) -> Result<Appointment, Rejection> {
        self.bookable()
            .check_start(service, ts("2026-01-01T00:00:00Z"), start)
    }
}
