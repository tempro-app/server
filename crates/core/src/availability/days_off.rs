//! Days off: what they take away, and that nothing else moves.

use jiff::civil::{Date, Weekday, date};
use proptest::prelude::*;

use super::test_support::*;
use super::*;
use crate::schedule::DailyInterval;

fn days(first: Date, last: Date) -> DayRange {
    DayRange::new(first, last).expect("days")
}

fn day(date: Date) -> DayRange {
    days(date, date)
}

const HOURS: [(Time, Time); 2] = [
    (Time::constant(9, 0, 0, 0), Time::constant(11, 0, 0, 0)),
    (Time::constant(16, 10, 0, 0), Time::constant(18, 0, 0, 0)),
];

fn closed(day: &Day, start: Timestamp) {
    assert_eq!(day.starts(&service(30, 0)), vec![]);
    let refused = Err(Rejection::OutsideWorkingHours);
    assert_eq!(day.check(&service(30, 0), start), refused);
}

#[test]
fn nothing_can_be_booked_on_a_day_off_of_the_business() {
    let mut open = Day::monday(&HOURS);
    assert!(open.check(&service(30, 0), mon(9, 0)).is_ok());
    open.calendar.closed_days = vec![day(MONDAY)];
    closed(&open, mon(9, 0));
}

#[test]
fn nothing_can_be_booked_on_a_day_off_of_the_professional() {
    let mut open = Day::monday(&HOURS);
    open.days_off = vec![day(date(2026, 1, 1)), days(date(2026, 2, 20), MONDAY)];
    closed(&open, mon(9, 0));
}

#[test]
fn the_days_around_a_day_off_stay_the_same() {
    let expected = Day::monday(&HOURS).starts(&service(30, 0));
    assert_eq!(expected.len(), 13);
    let around = [
        days(date(2026, 2, 1), date(2026, 3, 1)),
        days(date(2026, 3, 3), date(2026, 3, 9)),
    ];
    let mut open = Day::monday(&HOURS);
    open.days_off = around.to_vec();
    open.calendar.closed_days = around.to_vec();
    assert_eq!(open.starts(&service(30, 0)), expected);
}

/// The load that ranks professionals counts what is booked, day off or not.
#[test]
fn what_was_booked_before_the_day_off_still_counts() {
    let mut booked = Day::monday(&HOURS).with_appointments(&[appointment(mon(9, 0), 30, 0)]);
    booked.days_off = vec![day(MONDAY)];
    assert_eq!(booked.bookable().booked_time(), mins(30));
}

/// The grid starts at the opening of the business, whoever is away.
#[test]
fn the_others_keep_their_starts_when_a_professional_is_away() {
    let away = {
        let mut away = Day::monday(&HOURS);
        away.days_off = vec![day(MONDAY)];
        away
    };
    // Enters at 09:20, so the grid is not that of the shift.
    let working = Day::on(MONDAY, &HOURS, &[(hm(9, 20), hm(11, 0))]);
    let slots = any_professional_slots(
        &working.calendar,
        &[(1, &away), (2, &working)].map(|(id, day)| Candidate {
            id,
            offers_service: true,
            agenda: day.agenda(),
        }),
        &service(30, 0),
        ts("2026-01-01T00:00:00Z"),
        MONDAY,
    )
    .expect("resolvable");
    let starts: Vec<_> = slots.iter().map(|slot| slot.start).collect();
    assert_eq!(
        starts,
        mons(&[(9, 30), (9, 45), (10, 0), (10, 15), (10, 30)])
    );
    assert!(slots.iter().all(|slot| slot.professionals == [2]));
}

#[test]
fn a_listing_of_several_dates_leaves_out_only_the_days_off() {
    let mut open = Day::monday(&HOURS);
    for weekday in [Weekday::Tuesday, Weekday::Wednesday, Weekday::Thursday] {
        for calendar in [&mut open.calendar.opening_hours, &mut open.shifts] {
            let interval = DailyInterval::new(hm(9, 0), hm(10, 0)).expect("interval");
            calendar.add_interval(weekday, interval).expect("added");
        }
    }
    open.calendar.closed_days = vec![day(MONDAY)];
    open.days_off = vec![day(date(2026, 3, 4))];
    let candidate = Candidate {
        id: 1,
        offers_service: true,
        agenda: open.agenda(),
    };
    let now = ts("2026-01-01T00:00:00Z");
    let listed = openings(
        &open.calendar,
        &[candidate],
        &service(60, 0),
        now,
        MONDAY,
        4,
    );
    let counts: Vec<_> = listed
        .expect("resolvable")
        .iter()
        .map(|day| day.slots.len())
        .collect();
    assert_eq!(counts, [0, 1, 0, 1]);
}

/// The whole civil day is off, 23 or 25 hours long, and nothing of the next.
#[test]
fn a_day_off_follows_the_clock_changes() {
    let hours = [(hm(0, 0), hm(23, 59))];
    for changed in [SPRING_FORWARD, FALL_BACK] {
        let next = changed.tomorrow().expect("date");
        for (date, off, open) in [
            (changed, changed, false),
            (changed, next, true),
            (next, changed, true),
        ] {
            let mut around = Day::on(date, &hours, &hours);
            let expected = around.starts(&service(30, 0));
            assert!(!expected.is_empty());
            around.days_off = vec![day(off)];
            let expected = if open { expected } else { Vec::new() };
            assert_eq!(around.starts(&service(30, 0)), expected, "{date} {off}");
        }
    }
}

proptest! {
    /// A date is either untouched or without starts, for any ranges.
    #[test]
    fn a_date_is_untouched_unless_a_range_has_it(
        business in prop::collection::vec((-40_i32..40, 0_i32..20), 0..4),
        professional in prop::collection::vec((-40_i32..40, 0_i32..20), 0..4),
        step in 1_i64..60,
    ) {
        let range = |&(first, more): &(i32, i32)| {
            let first = MONDAY.saturating_add(jiff::Span::new().days(first));
            days(first, first.saturating_add(jiff::Span::new().days(more)))
        };
        let mut open = Day::monday(&HOURS).step(step);
        let expected = open.starts(&service(30, 5));
        open.calendar.closed_days = business.iter().map(range).collect();
        open.days_off = professional.iter().map(range).collect();
        let off = business
            .iter()
            .chain(&professional)
            .any(|&(first, more)| first <= 0 && 0 <= first + more);
        let expected = if off { Vec::new() } else { expected };
        prop_assert_eq!(open.starts(&service(30, 5)), expected);
    }
}
