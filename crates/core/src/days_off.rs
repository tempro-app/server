//! Days off: whole days on which a business is closed (a holiday) or one
//! professional does not work (a vacation).
//!
//! They are civil dates in the time zone of the business, not instants: a
//! change of that time zone or of the clock does not move them. An absence of
//! part of a day is a block of the agenda instead.

use core::fmt;

use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;

use crate::availability::calendar_day;
use crate::ids::{DayOffId, StaffId};
use crate::schedule::ScheduleError;
use crate::text::clean;

/// Why a day off was rejected. The input is never echoed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DayOffError {
    /// The last day is before the first one.
    #[error("the last day must not be before the first one")]
    InvertedDays,
    /// The reason is empty, too long or has control characters.
    #[error(
        "the reason must have 1 to {} characters and no control characters",
        DayOffReason::MAX_CHARS
    )]
    InvalidReason,
}

/// Consecutive civil days, both ends included. Never empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DayRange {
    first: Date,
    last: Date,
}

impl DayRange {
    /// The days from `first` to `last`, both included.
    ///
    /// # Errors
    /// [`DayOffError::InvertedDays`].
    pub fn new(first: Date, last: Date) -> Result<Self, DayOffError> {
        if last < first {
            return Err(DayOffError::InvertedDays);
        }
        Ok(Self { first, last })
    }

    /// The first day.
    #[must_use]
    pub const fn first(&self) -> Date {
        self.first
    }

    /// The last day, included.
    #[must_use]
    pub const fn last(&self) -> Date {
        self.last
    }

    /// How many days there are, at least 1.
    #[must_use]
    pub fn days(&self) -> i32 {
        (self.last - self.first).get_days() + 1
    }

    /// Whether `date` is one of the days.
    #[must_use]
    pub fn contains(&self, date: Date) -> bool {
        self.first <= date && date <= self.last
    }

    /// The instants at which the first day begins and the last one ends in
    /// `time_zone`. They are 23 or 25 hours apart for a day on which the clock
    /// changes.
    ///
    /// # Errors
    /// [`ScheduleError::Unresolvable`] for a day outside the supported range.
    pub fn bounds(&self, time_zone: &TimeZone) -> Result<(Timestamp, Timestamp), ScheduleError> {
        let (start, _) = calendar_day(self.first, time_zone)?;
        let (_, end) = calendar_day(self.last, time_zone)?;
        Ok((start, end))
    }
}

/// Why a day is off, for the business only: it may say something about the
/// health of somebody. `Debug` never shows it.
#[derive(Clone, PartialEq, Eq)]
pub struct DayOffReason(String);

impl DayOffReason {
    /// The longest accepted reason, in characters.
    pub const MAX_CHARS: usize = 200;

    /// Validates a reason: trimmed, 1 to 200 characters, no control
    /// characters.
    ///
    /// # Errors
    /// [`DayOffError::InvalidReason`].
    pub fn new(raw: &str) -> Result<Self, DayOffError> {
        clean(raw, Self::MAX_CHARS)
            .map(Self)
            .ok_or(DayOffError::InvalidReason)
    }

    /// The reason.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for DayOffReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DayOffReason(redacted)")
    }
}

/// Days on which the business is closed or a professional does not work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DayOff {
    /// The day off.
    pub id: DayOffId,
    /// The professional, or `None` for the whole business.
    pub staff: Option<StaffId>,
    /// Which days.
    pub days: DayRange,
    /// Why, for the business only.
    pub reason: Option<DayOffReason>,
}

#[cfg(test)]
mod tests {
    use jiff::SignedDuration;
    use jiff::civil::date;
    use uuid::Uuid;

    use super::*;

    fn days(first: Date, last: Date) -> DayRange {
        DayRange::new(first, last).expect("range")
    }

    fn zone(name: &str) -> TimeZone {
        TimeZone::get(name).expect("bundled tzdb")
    }

    #[test]
    fn both_ends_belong_to_the_range() {
        let range = days(date(2030, 2, 27), date(2030, 3, 2));
        assert_eq!(range.first(), date(2030, 2, 27));
        assert_eq!(range.last(), date(2030, 3, 2));
        assert_eq!(range.days(), 4);
        for (day, inside) in [
            (date(2030, 2, 26), false),
            (date(2030, 2, 27), true),
            (date(2030, 3, 1), true),
            (date(2030, 3, 2), true),
            (date(2030, 3, 3), false),
        ] {
            assert_eq!(range.contains(day), inside, "{day}");
        }
        let year = days(date(2031, 3, 1), date(2032, 2, 29));
        assert_eq!(year.days(), 366);
    }

    #[test]
    fn a_range_has_one_day_at_least() {
        let day = date(2030, 3, 4);
        assert_eq!(days(day, day).days(), 1);
        let inverted = DayRange::new(day, date(2030, 3, 3));
        assert_eq!(inverted, Err(DayOffError::InvertedDays));
    }

    /// Hours between the bounds of one day.
    fn hours(name: &str, day: Date) -> SignedDuration {
        let (start, end) = days(day, day).bounds(&zone(name)).expect("resolvable");
        end.duration_since(start)
    }

    #[test]
    fn the_bounds_follow_the_clock_of_the_business() {
        let day = days(date(2030, 7, 1), date(2030, 7, 2));
        let bounds = day.bounds(&zone("Europe/Madrid")).expect("resolvable");
        assert_eq!(bounds.0.to_string(), "2030-06-30T22:00:00Z");
        assert_eq!(bounds.1.to_string(), "2030-07-02T22:00:00Z");
        let bounds = day.bounds(&TimeZone::UTC).expect("resolvable");
        assert_eq!(bounds.0.to_string(), "2030-07-01T00:00:00Z");

        for (name, day, expected) in [
            ("Europe/Madrid", date(2026, 3, 29), 23),
            ("Europe/Madrid", date(2026, 10, 25), 25),
            // There the clock changes at midnight: the day has no 00:00.
            ("America/Havana", date(2024, 3, 10), 23),
        ] {
            let expected = SignedDuration::from_hours(expected);
            assert_eq!(hours(name, day), expected, "{name} {day}");
        }
    }

    #[test]
    fn days_nobody_can_resolve_are_reported() {
        let (early, late) = (date(-9999, 1, 1), date(9999, 12, 31));
        for range in [days(early, date(2030, 1, 1)), days(date(2030, 1, 1), late)] {
            let bounds = range.bounds(&TimeZone::UTC);
            assert!(matches!(bounds, Err(ScheduleError::Unresolvable { .. })));
        }
    }

    #[test]
    fn a_reason_is_short_text_that_debug_never_shows() {
        let reason = DayOffReason::new("  Médico ").expect("reason");
        assert_eq!(reason.as_str(), "Médico");
        assert!(DayOffReason::new(&"ñ".repeat(200)).is_ok());
        for raw in ["", "  ", "a\nb", &"ñ".repeat(201)] {
            assert_eq!(DayOffReason::new(raw), Err(DayOffError::InvalidReason));
        }
        let day = date(2030, 3, 4);
        let day_off = DayOff {
            id: DayOffId::new(Uuid::from_u128(1)),
            staff: None,
            days: days(day, day),
            reason: Some(reason),
        };
        let shown = format!("{day_off:?}");
        assert!(shown.contains("DayOffReason(redacted)"), "{shown}");
        assert!(!shown.contains("dico"), "{shown}");
    }

    #[test]
    fn errors_describe_themselves() {
        assert_eq!(
            DayOffError::InvertedDays.to_string(),
            "the last day must not be before the first one"
        );
        assert_eq!(
            DayOffError::InvalidReason.to_string(),
            "the reason must have 1 to 200 characters and no control characters"
        );
    }
}
