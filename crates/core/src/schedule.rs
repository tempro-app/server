//! Weekly working schedule of a staff member or a salon.
//!
//! Opening hours are expressed as civil (wall-clock) times per weekday. A
//! schedule carries no time zone of its own: it is resolved into absolute
//! [`TimeRange`]s for a given date in the time zone of the business, so the
//! schedules of a business and its professionals can never disagree on it.
//! Daylight saving time transitions are handled explicitly.
//!
//! # Limitations
//!
//! Bounds are whole minutes and an interval ends at 23:59 at the latest:
//! 24:00 cannot be expressed, so the last minute of a day is never working
//! time and shifts cannot cross midnight.

use jiff::civil::{Date, Time, Weekday};
use jiff::tz::{AmbiguousOffset, TimeZone};
use jiff::{SignedDuration, Timestamp};

use crate::time_range::TimeRange;

/// Errors raised while building or evaluating a [`WeeklySchedule`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ScheduleError {
    /// The interval end is not strictly after its start.
    #[error("daily interval end ({end}) must be strictly after its start ({start})")]
    EmptyOrInvertedInterval {
        /// Requested start.
        start: Time,
        /// Requested end.
        end: Time,
    },
    /// The new interval overlaps an interval already defined for that weekday.
    #[error("interval {new} overlaps existing interval {existing} on {weekday:?}")]
    OverlappingIntervals {
        /// Day of the week.
        weekday: Weekday,
        /// Interval already in the schedule.
        existing: DailyInterval,
        /// Interval being added.
        new: DailyInterval,
    },
    /// An interval bound has seconds or sub-second digits.
    #[error("daily interval bounds must be whole minutes, got {0}")]
    NotWholeMinute(Time),
    /// A civil date/time could not be mapped to an instant (out of supported range).
    #[error("cannot resolve {date} in the schedule time zone: {reason}")]
    Unresolvable {
        /// Date being evaluated.
        date: Date,
        /// Underlying reason reported by the time library.
        reason: String,
    },
}

/// A half-open wall-clock interval `[start, end)` within a single day.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DailyInterval {
    start: Time,
    end: Time,
}

impl DailyInterval {
    /// Creates the wall-clock interval `[start, end)`.
    ///
    /// # Errors
    /// - [`ScheduleError::NotWholeMinute`] when a bound has seconds.
    /// - [`ScheduleError::EmptyOrInvertedInterval`] when `end <= start`.
    pub fn new(start: Time, end: Time) -> Result<Self, ScheduleError> {
        for bound in [start, end] {
            if bound.second() != 0 || bound.subsec_nanosecond() != 0 {
                return Err(ScheduleError::NotWholeMinute(bound));
            }
        }
        if end <= start {
            return Err(ScheduleError::EmptyOrInvertedInterval { start, end });
        }
        Ok(Self { start, end })
    }

    /// Inclusive start.
    #[must_use]
    pub const fn start(&self) -> Time {
        self.start
    }

    /// Exclusive end.
    #[must_use]
    pub const fn end(&self) -> Time {
        self.end
    }

    fn overlaps(&self, other: &Self) -> bool {
        self.start < other.end && other.start < self.end
    }
}

impl core::fmt::Display for DailyInterval {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "[{}, {})", self.start, self.end)
    }
}

/// Working intervals for each day of the week, in wall-clock time.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WeeklySchedule {
    days: [Vec<DailyInterval>; 7],
}

impl WeeklySchedule {
    /// Creates an empty schedule (closed every day).
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a working interval to `weekday`, keeping intervals sorted.
    ///
    /// Adjacent intervals (`a.end == b.start`) are accepted.
    ///
    /// # Errors
    /// Returns [`ScheduleError::OverlappingIntervals`] if it overlaps an existing one.
    pub fn add_interval(
        &mut self,
        weekday: Weekday,
        interval: DailyInterval,
    ) -> Result<(), ScheduleError> {
        let day = &mut self.days[day_index(weekday)];
        if let Some(existing) = day.iter().find(|i| i.overlaps(&interval)) {
            return Err(ScheduleError::OverlappingIntervals {
                weekday,
                existing: *existing,
                new: interval,
            });
        }
        // No two intervals of a day share a start (that would overlap), so
        // sorting by start alone keeps a single, well-defined order.
        day.push(interval);
        day.sort_unstable_by_key(|i| i.start);
        Ok(())
    }

    /// Intervals defined for `weekday`, sorted by start time.
    #[must_use]
    pub fn intervals_on(&self, weekday: Weekday) -> &[DailyInterval] {
        &self.days[day_index(weekday)]
    }

    /// How many intervals the weekday with the most of them has.
    pub(crate) fn busiest_day(&self) -> usize {
        self.days.iter().map(Vec::len).max().unwrap_or_default()
    }

    /// Absolute working ranges for `date` in `time_zone`, in chronological order.
    ///
    /// Wall-clock times that do not exist (spring-forward gap) resolve to the
    /// end of the gap, that is, the transition instant: an interval that
    /// starts or ends inside the gap keeps exactly its real part. Ambiguous
    /// times (fall-back fold) resolve to the earlier instant.
    ///
    /// # Errors
    /// Returns [`ScheduleError::Unresolvable`] for dates outside the supported range.
    pub fn working_ranges(
        &self,
        date: Date,
        time_zone: &TimeZone,
    ) -> Result<Vec<TimeRange>, ScheduleError> {
        let mut ranges = Vec::new();
        for interval in self.intervals_on(date.weekday()) {
            let start = resolve(time_zone, date, interval.start)?;
            let end = resolve(time_zone, date, interval.end)?;
            // An interval that lies entirely inside a spring-forward gap
            // collapses to nothing (start == end): there is no time to work in it.
            if let Ok(range) = TimeRange::new(start, end) {
                ranges.push(range);
            }
        }
        Ok(ranges)
    }
}

/// The instant of the wall-clock `time` on `date` in `time_zone`; see
/// [`WeeklySchedule::working_ranges`] for gaps and folds.
pub(crate) fn resolve(
    time_zone: &TimeZone,
    date: Date,
    time: Time,
) -> Result<Timestamp, ScheduleError> {
    let ambiguous = time_zone.to_ambiguous_timestamp(date.to_datetime(time));
    let in_gap = matches!(ambiguous.offset(), AmbiguousOffset::Gap { .. });
    // "Compatible" disambiguation: earlier instant in a fold; in a gap,
    // the wall-clock time shifted forward by the gap length.
    let compatible = ambiguous
        .compatible()
        .map_err(|err| ScheduleError::Unresolvable {
            date,
            reason: err.to_string(),
        })?;
    if !in_gap {
        return Ok(compatible);
    }
    // Inside a gap the earliest real instant at or after the requested
    // wall-clock time is the transition itself, which is the latest
    // transition at or before the shifted-forward instant.
    // `preceding` excludes its argument, and `compatible` may be exactly
    // the transition instant, so probe one nanosecond later to include it.
    // The addition only overflows at `Timestamp::MAX`, where no gap can
    // exist; falling back to `compatible` then keeps a valid instant.
    let probe = compatible
        .checked_add(SignedDuration::from_nanos(1))
        .unwrap_or(compatible);
    Ok(time_zone
        .preceding(probe)
        .next()
        .map_or(compatible, |transition| transition.timestamp()))
}

fn day_index(weekday: Weekday) -> usize {
    usize::from(weekday.to_monday_zero_offset().unsigned_abs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::SignedDuration;
    use jiff::civil::{date, time};

    fn madrid() -> TimeZone {
        TimeZone::get("Europe/Madrid").expect("bundled tzdb contains Europe/Madrid")
    }

    fn hm(h: i8, m: i8) -> Time {
        time(h, m, 0, 0)
    }

    fn interval(start: Time, end: Time) -> DailyInterval {
        DailyInterval::new(start, end).expect("valid interval literal")
    }

    fn ts(s: &str) -> Timestamp {
        s.parse().expect("valid timestamp literal")
    }

    fn range(start: &str, end: &str) -> TimeRange {
        TimeRange::new(ts(start), ts(end)).expect("valid range literal")
    }

    #[test]
    fn daily_interval_rejects_zero_length() {
        assert_eq!(
            DailyInterval::new(hm(9, 0), hm(9, 0)),
            Err(ScheduleError::EmptyOrInvertedInterval {
                start: hm(9, 0),
                end: hm(9, 0)
            })
        );
    }

    #[test]
    fn daily_interval_rejects_inverted() {
        assert!(matches!(
            DailyInterval::new(hm(14, 0), hm(9, 0)),
            Err(ScheduleError::EmptyOrInvertedInterval { .. })
        ));
    }

    #[test]
    fn daily_interval_exposes_bounds_and_display() {
        let i = interval(hm(9, 0), hm(14, 0));
        assert_eq!(i.start(), hm(9, 0));
        assert_eq!(i.end(), hm(14, 0));
        assert_eq!(i.to_string(), "[09:00:00, 14:00:00)");
    }

    #[test]
    fn empty_schedule_is_closed_every_day() {
        let s = WeeklySchedule::new();
        assert_eq!(s.working_ranges(date(2026, 3, 2), &madrid()), Ok(vec![]));
        assert!(s.intervals_on(Weekday::Monday).is_empty());
        assert_eq!(s, WeeklySchedule::default());
    }

    #[test]
    fn split_shift_on_monday_in_winter_time() {
        let mut s = WeeklySchedule::new();
        s.add_interval(Weekday::Monday, interval(hm(9, 0), hm(14, 0)))
            .expect("no overlap");
        s.add_interval(Weekday::Monday, interval(hm(16, 0), hm(20, 0)))
            .expect("no overlap");

        // 2026-03-02 is a Monday; Madrid is UTC+1 in winter.
        assert_eq!(
            s.working_ranges(date(2026, 3, 2), &madrid()),
            Ok(vec![
                range("2026-03-02T08:00:00Z", "2026-03-02T13:00:00Z"),
                range("2026-03-02T15:00:00Z", "2026-03-02T19:00:00Z"),
            ])
        );
    }

    #[test]
    fn summer_time_uses_utc_plus_two() {
        let mut s = WeeklySchedule::new();
        s.add_interval(Weekday::Monday, interval(hm(9, 0), hm(14, 0)))
            .expect("no overlap");
        // 2026-06-01 is a Monday; Madrid is UTC+2 in summer.
        assert_eq!(
            s.working_ranges(date(2026, 6, 1), &madrid()),
            Ok(vec![range("2026-06-01T07:00:00Z", "2026-06-01T12:00:00Z")])
        );
    }

    #[test]
    fn other_weekdays_stay_closed() {
        let mut s = WeeklySchedule::new();
        s.add_interval(Weekday::Monday, interval(hm(9, 0), hm(14, 0)))
            .expect("no overlap");
        // 2026-03-03 is a Tuesday.
        assert_eq!(s.working_ranges(date(2026, 3, 3), &madrid()), Ok(vec![]));
    }

    #[test]
    fn intervals_are_kept_sorted_regardless_of_insertion_order() {
        let mut s = WeeklySchedule::new();
        s.add_interval(Weekday::Friday, interval(hm(16, 0), hm(20, 0)))
            .expect("no overlap");
        s.add_interval(Weekday::Friday, interval(hm(9, 0), hm(14, 0)))
            .expect("no overlap");
        assert_eq!(
            s.intervals_on(Weekday::Friday),
            &[
                interval(hm(9, 0), hm(14, 0)),
                interval(hm(16, 0), hm(20, 0))
            ]
        );
    }

    #[test]
    fn overlapping_intervals_are_rejected() {
        let mut s = WeeklySchedule::new();
        let existing = interval(hm(9, 0), hm(14, 0));
        let new = interval(hm(13, 0), hm(15, 0));
        s.add_interval(Weekday::Monday, existing)
            .expect("no overlap");
        let err = s.add_interval(Weekday::Monday, new).expect_err("overlap");
        assert_eq!(
            err,
            ScheduleError::OverlappingIntervals {
                weekday: Weekday::Monday,
                existing,
                new
            }
        );
        assert_eq!(
            err.to_string(),
            "interval [13:00:00, 15:00:00) overlaps existing interval [09:00:00, 14:00:00) on Monday"
        );
        assert_eq!(s.intervals_on(Weekday::Monday), &[existing]);
    }

    #[test]
    fn adjacent_intervals_are_accepted() {
        let mut s = WeeklySchedule::new();
        s.add_interval(Weekday::Monday, interval(hm(9, 0), hm(14, 0)))
            .expect("no overlap");
        s.add_interval(Weekday::Monday, interval(hm(14, 0), hm(15, 0)))
            .expect("adjacent is fine");
        assert_eq!(s.intervals_on(Weekday::Monday).len(), 2);
    }

    #[test]
    fn an_interval_ending_where_an_existing_one_starts_is_accepted() {
        let mut s = WeeklySchedule::new();
        s.add_interval(Weekday::Monday, interval(hm(14, 0), hm(15, 0)))
            .expect("no overlap");
        s.add_interval(Weekday::Monday, interval(hm(9, 0), hm(14, 0)))
            .expect("adjacent before is fine");
        assert_eq!(
            s.intervals_on(Weekday::Monday),
            &[
                interval(hm(9, 0), hm(14, 0)),
                interval(hm(14, 0), hm(15, 0))
            ]
        );
    }

    #[test]
    fn same_interval_on_another_day_is_independent() {
        let mut s = WeeklySchedule::new();
        let i = interval(hm(9, 0), hm(14, 0));
        s.add_interval(Weekday::Monday, i).expect("no overlap");
        s.add_interval(Weekday::Tuesday, i).expect("different day");
        assert_eq!(s.intervals_on(Weekday::Tuesday), &[i]);
    }

    #[test]
    fn spring_forward_day_loses_one_hour() {
        // 2026-03-29 (Sunday): Madrid jumps from 02:00 to 03:00.
        let mut s = WeeklySchedule::new();
        s.add_interval(Weekday::Sunday, interval(hm(1, 0), hm(4, 0)))
            .expect("no overlap");
        let ranges = s
            .working_ranges(date(2026, 3, 29), &madrid())
            .expect("resolvable");
        assert_eq!(
            ranges,
            vec![range("2026-03-29T00:00:00Z", "2026-03-29T02:00:00Z")]
        );
        assert_eq!(ranges[0].duration(), SignedDuration::from_hours(2));
    }

    #[test]
    fn start_inside_the_spring_gap_starts_when_the_gap_ends() {
        let mut s = WeeklySchedule::new();
        s.add_interval(Weekday::Sunday, interval(hm(2, 30), hm(5, 0)))
            .expect("no overlap");
        // 02:30 does not exist; work starts at 03:00 CEST (01:00Z).
        assert_eq!(
            s.working_ranges(date(2026, 3, 29), &madrid()),
            Ok(vec![range("2026-03-29T01:00:00Z", "2026-03-29T03:00:00Z")])
        );
    }

    #[test]
    fn interval_straddling_the_end_of_the_spring_gap_keeps_its_real_part() {
        // [02:30, 03:15): 02:00-03:00 does not exist on 2026-03-29, but
        // 03:00-03:15 CEST (01:00Z-01:15Z) is real working time.
        let mut s = WeeklySchedule::new();
        s.add_interval(Weekday::Sunday, interval(hm(2, 30), hm(3, 15)))
            .expect("no overlap");
        assert_eq!(
            s.working_ranges(date(2026, 3, 29), &madrid()),
            Ok(vec![range("2026-03-29T01:00:00Z", "2026-03-29T01:15:00Z")])
        );
    }

    #[test]
    fn interval_ending_inside_the_spring_gap_ends_at_the_transition() {
        // [01:00, 02:30): only 01:00-02:00 CET (00:00Z-01:00Z) exists.
        let mut s = WeeklySchedule::new();
        s.add_interval(Weekday::Sunday, interval(hm(1, 0), hm(2, 30)))
            .expect("no overlap");
        assert_eq!(
            s.working_ranges(date(2026, 3, 29), &madrid()),
            Ok(vec![range("2026-03-29T00:00:00Z", "2026-03-29T01:00:00Z")])
        );
    }

    #[test]
    fn start_inside_the_fall_back_fold_uses_the_earlier_instant() {
        // 2026-10-25: 02:00-03:00 happens twice; 02:30 resolves to the first
        // occurrence (02:30 CEST = 00:30Z); 04:00 CET is 03:00Z.
        let mut s = WeeklySchedule::new();
        s.add_interval(Weekday::Sunday, interval(hm(2, 30), hm(4, 0)))
            .expect("no overlap");
        assert_eq!(
            s.working_ranges(date(2026, 10, 25), &madrid()),
            Ok(vec![range("2026-10-25T00:30:00Z", "2026-10-25T03:00:00Z")])
        );
    }

    #[test]
    fn interval_swallowed_by_the_spring_gap_is_skipped() {
        let mut s = WeeklySchedule::new();
        s.add_interval(Weekday::Sunday, interval(hm(2, 30), hm(3, 0)))
            .expect("no overlap");
        s.add_interval(Weekday::Sunday, interval(hm(10, 0), hm(11, 0)))
            .expect("no overlap");
        assert_eq!(
            s.working_ranges(date(2026, 3, 29), &madrid()),
            Ok(vec![range("2026-03-29T08:00:00Z", "2026-03-29T09:00:00Z")])
        );
    }

    #[test]
    fn fall_back_day_gains_one_hour() {
        // 2026-10-25 (Sunday): Madrid goes back from 03:00 to 02:00.
        let mut s = WeeklySchedule::new();
        s.add_interval(Weekday::Sunday, interval(hm(1, 0), hm(4, 0)))
            .expect("no overlap");
        let ranges = s
            .working_ranges(date(2026, 10, 25), &madrid())
            .expect("resolvable");
        assert_eq!(
            ranges,
            vec![range("2026-10-24T23:00:00Z", "2026-10-25T03:00:00Z")]
        );
        assert_eq!(ranges[0].duration(), SignedDuration::from_hours(4));
    }

    #[test]
    fn dates_beyond_the_supported_range_are_reported() {
        let mut s = WeeklySchedule::new();
        let last = date(9999, 12, 31);
        s.add_interval(last.weekday(), interval(hm(10, 0), hm(11, 0)))
            .expect("no overlap");
        let err = s
            .working_ranges(last, &TimeZone::UTC)
            .expect_err("beyond Timestamp::MAX");
        assert!(matches!(err, ScheduleError::Unresolvable { date, .. } if date == last));
        assert!(err.to_string().starts_with("cannot resolve 9999-12-31"));
    }

    #[test]
    fn interval_ending_beyond_the_supported_range_is_reported() {
        // Timestamp::MAX is 9999-12-30T22:00:00.999999999Z: 21:00 resolves, 23:00 does not.
        let mut s = WeeklySchedule::new();
        let day = date(9999, 12, 30);
        s.add_interval(day.weekday(), interval(hm(21, 0), hm(23, 0)))
            .expect("no overlap");
        let err = s
            .working_ranges(day, &TimeZone::UTC)
            .expect_err("end beyond Timestamp::MAX");
        assert!(matches!(err, ScheduleError::Unresolvable { date, .. } if date == day));
    }

    #[test]
    fn daily_interval_rejects_bounds_with_seconds() {
        let start = time(9, 0, 30, 0);
        assert_eq!(
            DailyInterval::new(start, hm(10, 0)),
            Err(ScheduleError::NotWholeMinute(start))
        );
        let end = time(10, 0, 0, 1);
        assert_eq!(
            DailyInterval::new(hm(9, 0), end),
            Err(ScheduleError::NotWholeMinute(end))
        );
        assert_eq!(
            ScheduleError::NotWholeMinute(start).to_string(),
            "daily interval bounds must be whole minutes, got 09:00:30"
        );
    }

    #[test]
    fn the_same_schedule_resolves_in_the_time_zone_it_is_given() {
        let mut s = WeeklySchedule::new();
        s.add_interval(Weekday::Monday, interval(hm(9, 0), hm(14, 0)))
            .expect("no overlap");
        assert_eq!(
            s.working_ranges(date(2026, 3, 2), &TimeZone::UTC),
            Ok(vec![range("2026-03-02T09:00:00Z", "2026-03-02T14:00:00Z")])
        );
    }

    #[test]
    fn the_latest_possible_closing_time_is_23_59() {
        // Known limitation: an interval cannot end at 24:00, so the last
        // minute of the day is never working time and shifts cannot cross
        // midnight.
        let mut s = WeeklySchedule::new();
        s.add_interval(Weekday::Monday, interval(hm(20, 0), hm(23, 59)))
            .expect("no overlap");
        assert_eq!(
            s.working_ranges(date(2026, 3, 2), &madrid()),
            Ok(vec![range("2026-03-02T19:00:00Z", "2026-03-02T22:59:00Z")])
        );
        assert!(matches!(
            DailyInterval::new(hm(23, 0), hm(0, 0)),
            Err(ScheduleError::EmptyOrInvertedInterval { .. })
        ));
    }

    #[test]
    fn end_inside_the_fall_back_fold_uses_the_earlier_instant() {
        // [01:00, 02:30) on 2026-10-25 ends at the first 02:30 (CEST, 00:30Z):
        // the repeated 02:00-02:30 CET is not working time.
        let mut s = WeeklySchedule::new();
        s.add_interval(Weekday::Sunday, interval(hm(1, 0), hm(2, 30)))
            .expect("no overlap");
        assert_eq!(
            s.working_ranges(date(2026, 10, 25), &madrid()),
            Ok(vec![range("2026-10-24T23:00:00Z", "2026-10-25T00:30:00Z")])
        );
    }

    #[test]
    fn interval_inside_the_fall_back_fold_covers_only_its_first_occurrence() {
        // [02:15, 02:45) lies inside the repeated hour: only the CEST pass counts.
        let mut s = WeeklySchedule::new();
        s.add_interval(Weekday::Sunday, interval(hm(2, 15), hm(2, 45)))
            .expect("no overlap");
        assert_eq!(
            s.working_ranges(date(2026, 10, 25), &madrid()),
            Ok(vec![range("2026-10-25T00:15:00Z", "2026-10-25T00:45:00Z")])
        );
    }
}
