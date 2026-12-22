//! The listing customers see: the open starts of several consecutive dates.

use jiff::Timestamp;
use jiff::civil::Date;

use super::{
    AnyProfessionalError, BusinessCalendar, Candidate, OpenSlot, ServiceTiming,
    any_professional_slots,
};

/// The open starts of one business date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DayOpenings<Id> {
    /// The civil date in the business time zone.
    pub date: Date,
    /// Its starts, in increasing order. Empty when nothing is open.
    pub slots: Vec<OpenSlot<Id>>,
}

/// The open starts of `service` on `days` consecutive dates from `first`,
/// one entry per date (fewer only past the last representable date).
///
/// The agendas of `candidates` must cover the whole period: load them with
/// [`BusinessCalendar::agenda_window`].
///
/// # Errors
/// As [`any_professional_slots`].
pub fn openings<Id: Ord + Clone>(
    calendar: &BusinessCalendar,
    candidates: &[Candidate<'_, Id>],
    service: &ServiceTiming,
    now: Timestamp,
    first: Date,
    days: usize,
) -> Result<Vec<DayOpenings<Id>>, AnyProfessionalError> {
    core::iter::successors(Some(first), |date| date.tomorrow().ok())
        .take(days)
        .map(|date| {
            let slots = any_professional_slots(calendar, candidates, service, now, date)?;
            Ok(DayOpenings { date, slots })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use jiff::SignedDuration;
    use jiff::civil::date;

    use super::*;
    use crate::availability::test_support::{
        Day, MONDAY, SPRING_FORWARD, appointment, hm, local, service, ts,
    };
    use crate::schedule::ScheduleError;

    fn candidate(day: &Day) -> [Candidate<'_, u8>; 1] {
        [Candidate {
            id: 1,
            offers_service: true,
            agenda: day.agenda(),
        }]
    }

    #[test]
    fn every_date_is_listed_with_its_own_starts() {
        let next = date(2026, 3, 9);
        // Open on Mondays 09:00-10:00; the second one has a booking.
        let day = Day::monday(&[(hm(9, 0), hm(10, 0))])
            .step(30)
            .with_appointments(&[appointment(local(next, 9, 0), 30, 0)]);
        let listed = openings(
            &day.calendar,
            &candidate(&day),
            &service(30, 0),
            ts("2026-01-01T00:00:00Z"),
            MONDAY,
            8,
        )
        .expect("resolvable");

        assert_eq!(listed.len(), 8);
        for (offset, entry) in listed.iter().enumerate() {
            let expected = date(2026, 3, 2 + i8::try_from(offset).expect("small"));
            assert_eq!(entry.date, expected);
        }
        let starts = |i: usize| listed[i].slots.iter().map(|s| s.start).collect::<Vec<_>>();
        assert_eq!(starts(0), [local(MONDAY, 9, 0), local(MONDAY, 9, 30)]);
        assert_eq!(starts(7), [local(next, 9, 30)]);
        assert!((1..7).all(|i| listed[i].slots.is_empty()));
    }

    #[test]
    fn errors_of_any_date_are_reported() {
        let day = Day::monday(&[]);
        let [one] = candidate(&day);
        let result = openings(
            &day.calendar,
            &[one, one],
            &service(30, 0),
            Timestamp::UNIX_EPOCH,
            MONDAY,
            1,
        );
        assert_eq!(
            result,
            Err(AnyProfessionalError::DuplicateCandidate { index: 1 })
        );
    }

    #[test]
    fn the_agenda_window_covers_the_dates_and_the_reach_of_the_service() {
        let calendar = Day::monday(&[]).calendar;
        let window = |first, last| calendar.agenda_window(first, last, &service(30, 15));

        let one = window(MONDAY, MONDAY).expect("one day");
        assert_eq!(one.start(), local(MONDAY, 0, 0));
        assert_eq!(one.end(), local(date(2026, 3, 3), 0, 45));

        // 23 hours of the spring-forward date, plus the reach.
        let short = window(SPRING_FORWARD, SPRING_FORWARD).expect("DST day");
        assert_eq!(short.duration(), SignedDuration::from_mins(23 * 60 + 45));

        let week = window(MONDAY, date(2026, 3, 8)).expect("a week");
        assert_eq!(week.duration(), SignedDuration::from_mins(7 * 24 * 60 + 45));

        assert!(matches!(
            window(date(2026, 3, 8), MONDAY),
            Err(ScheduleError::Unresolvable { date, .. }) if date.day() == 8
        ));
        assert!(window(date(-9999, 1, 1), MONDAY).is_err());
    }
}
