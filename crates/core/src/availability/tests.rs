//! Business rules of the availability engine, one scenario per test.

use jiff::Timestamp;
use jiff::civil::date;
use jiff::tz::TimeZone;

use super::test_support::*;
use super::*;

// ------------------------------------------------------------ working time

#[test]
fn closed_business_offers_nothing() {
    let day = Day::on(MONDAY, &[], &[(hm(9, 0), hm(14, 0))]);
    assert_eq!(day.starts(&service(30, 0)), vec![]);
    assert_eq!(
        day.check(&service(30, 0), mon(9, 0)),
        Err(Rejection::OutsideWorkingHours)
    );
}

#[test]
fn professional_off_duty_offers_nothing() {
    let day = Day::on(MONDAY, &[(hm(9, 0), hm(14, 0))], &[]);
    assert_eq!(day.starts(&service(30, 0)), vec![]);
}

#[test]
fn other_weekdays_offer_nothing() {
    let mut day = Day::monday(&[(hm(9, 0), hm(14, 0))]);
    day.date = date(2026, 3, 3); // Tuesday
    assert_eq!(day.starts(&service(30, 0)), vec![]);
}

#[test]
fn identical_schedules_offer_the_whole_range() {
    let day = Day::monday(&[(hm(9, 0), hm(10, 0))]);
    assert_eq!(
        day.starts(&service(30, 0)),
        mons(&[(9, 0), (9, 15), (9, 30)])
    );
}

#[test]
fn service_ending_exactly_at_closing_time_fits() {
    let day = Day::monday(&[(hm(9, 0), hm(10, 0))]);
    assert!(day.check(&service(30, 0), mon(9, 30)).is_ok());
    assert_eq!(
        day.check(&service(30, 0), mon(9, 45)),
        Err(Rejection::OutsideWorkingHours)
    );
}

#[test]
fn only_time_shared_by_business_and_professional_is_offered() {
    // Business 09:00-11:00, professional 10:30-18:00: shared 10:30-11:00.
    let day = Day::on(MONDAY, &[(hm(9, 0), hm(11, 0))], &[(hm(10, 30), hm(18, 0))]);
    assert_eq!(day.starts(&service(30, 0)), mons(&[(10, 30)]));
}

#[test]
fn split_shifts_are_intersected_pairwise() {
    // Business 09-12 and 15-19, professional 11-16: shared 11-12 and 15-16.
    let day = Day::on(
        MONDAY,
        &[(hm(9, 0), hm(12, 0)), (hm(15, 0), hm(19, 0))],
        &[(hm(11, 0), hm(16, 0))],
    )
    .step(30);
    assert_eq!(day.starts(&service(60, 0)), mons(&[(11, 0), (15, 0)]));
}

#[test]
fn nothing_is_offered_during_a_break() {
    let day = Day::monday(&[(hm(9, 0), hm(10, 0)), (hm(11, 0), hm(12, 0))]).step(30);
    assert_eq!(
        day.starts(&service(30, 0)),
        mons(&[(9, 0), (9, 30), (11, 0), (11, 30)])
    );
}

#[test]
fn adjacent_intervals_form_one_continuous_range() {
    // 09:00-10:00 and 10:00-11:00: a one hour service may start at 09:30.
    let day = Day::monday(&[(hm(9, 0), hm(10, 0)), (hm(10, 0), hm(11, 0))]).step(30);
    assert_eq!(
        day.starts(&service(60, 0)),
        mons(&[(9, 0), (9, 30), (10, 0)])
    );
}

#[test]
fn working_range_shorter_than_the_service_offers_nothing() {
    // 20 minutes of work, a 30 minute service, a 15 minute step.
    let day = Day::monday(&[(hm(9, 0), hm(9, 20))]);
    assert_eq!(day.starts(&service(30, 0)), vec![]);
}

#[test]
fn working_range_shorter_than_the_step_offers_its_grid_start_only() {
    // Professional 10:00-10:10 inside 09:00-12:00 opening, 15 minute grid.
    let day = Day::on(MONDAY, &[(hm(9, 0), hm(12, 0))], &[(hm(10, 0), hm(10, 10))]);
    assert_eq!(day.starts(&service(10, 0)), mons(&[(10, 0)]));
}

#[test]
fn working_range_between_two_grid_starts_offers_nothing() {
    // Professional 10:05-10:12: neither 10:00 nor 10:15 lies inside it.
    let day = Day::on(MONDAY, &[(hm(9, 0), hm(12, 0))], &[(hm(10, 5), hm(10, 12))]);
    assert_eq!(day.starts(&service(5, 0)), vec![]);
}

#[test]
fn busy_range_equal_to_the_working_range_offers_nothing() {
    let day = Day::monday(&[(hm(9, 0), hm(14, 0))]).with_blocks(&[block(mon(9, 0), mon(14, 0))]);
    assert_eq!(day.starts(&service(15, 0)), vec![]);
}

#[test]
fn starts_never_have_seconds() {
    // Whole-minute schedules, services and steps only produce whole minutes.
    let day = Day::on(MONDAY, &[(hm(9, 7), hm(14, 0))], &[(hm(9, 13), hm(13, 0))]).step(7);
    let starts = day.starts(&service(23, 4));
    assert!(!starts.is_empty());
    assert!(
        starts
            .iter()
            .all(|s| s.as_second() % 60 == 0 && s.subsec_nanosecond() == 0)
    );
}

// --------------------------------------------------------------------- grid

#[test]
fn grid_is_anchored_to_the_business_opening_not_to_the_professional() {
    // Business opens 09:00, the professional starts at 09:07: no 09:07/09:22.
    let day = Day::on(MONDAY, &[(hm(9, 0), hm(10, 0))], &[(hm(9, 7), hm(10, 0))]);
    assert_eq!(
        day.starts(&service(15, 0)),
        mons(&[(9, 15), (9, 30), (9, 45)])
    );
    assert_eq!(
        day.check(&service(15, 0), mon(9, 7)),
        Err(Rejection::OffGrid)
    );
}

#[test]
fn professionals_with_different_shifts_share_one_grid() {
    let opening = [(hm(9, 0), hm(13, 0))];
    let early = Day::on(MONDAY, &opening, &[(hm(9, 0), hm(11, 0))]).step(20);
    let late = Day::on(MONDAY, &opening, &[(hm(10, 10), hm(13, 0))]).step(20);
    let on_grid = |starts: Vec<Timestamp>| {
        starts
            .iter()
            .all(|s| s.duration_since(mon(9, 0)).as_mins() % 20 == 0)
    };
    assert!(on_grid(early.starts(&service(30, 0))));
    assert!(on_grid(late.starts(&service(30, 0))));
    assert_eq!(late.starts(&service(30, 0)).first(), Some(&mon(10, 20)));
}

#[test]
fn grid_keeps_the_morning_anchor_after_a_break() {
    // Opening 09:00-14:00 and 16:10-20:00 with a 15 minute step: the
    // afternoon starts at 16:15, not 16:10 (documented choice).
    let day = Day::monday(&[(hm(9, 0), hm(14, 0)), (hm(16, 10), hm(20, 0))]);
    let afternoon: Vec<_> = day
        .starts(&service(30, 0))
        .into_iter()
        .filter(|&s| s >= mon(16, 0))
        .take(2)
        .collect();
    assert_eq!(afternoon, mons(&[(16, 15), (16, 30)]));
}

#[test]
fn busy_items_do_not_move_the_grid() {
    // An appointment ending at 09:20 on a 15 minute grid: next start 09:30.
    let day =
        Day::monday(&[(hm(9, 0), hm(10, 0))]).with_appointments(&[appointment(mon(9, 0), 20, 0)]);
    assert_eq!(day.starts(&service(15, 0)), mons(&[(9, 30), (9, 45)]));
}

#[test]
fn starts_that_are_not_whole_minutes_are_off_grid() {
    // A fixed UTC+00:00:30 zone puts 09:00 local at 08:59:30Z: every grid
    // point has seconds, so no appointment it could produce is storable.
    let offset = jiff::tz::Offset::from_seconds(30).expect("valid offset");
    let mut day = Day::monday(&[(hm(9, 0), hm(10, 0))]);
    day.calendar.time_zone = TimeZone::fixed(offset);
    assert_eq!(day.starts(&service(15, 0)), vec![]);
    for start in [ts("2026-03-02T08:59:30Z"), ts("2026-03-02T09:14:30Z")] {
        assert_eq!(day.check(&service(15, 0), start), Err(Rejection::OffGrid));
    }
    // Whole-minute starts inside the same working time are off the grid too.
    assert_eq!(
        day.check(&service(15, 0), ts("2026-03-02T09:00:00Z")),
        Err(Rejection::OffGrid)
    );
}

#[test]
fn step_longer_than_the_service_leaves_gaps() {
    let day = Day::monday(&[(hm(9, 0), hm(11, 0))]).step(45);
    assert_eq!(
        day.starts(&service(15, 0)),
        mons(&[(9, 0), (9, 45), (10, 30)])
    );
}

// ------------------------------------------------- buffer and busy (C2, I1)

#[test]
fn existing_appointments_block_their_own_snapshot_buffer() {
    // Booked earlier: 30 minutes at 09:00 with a 15 minute buffer (blocked
    // until 09:45). The service now has no buffer: the snapshot still counts.
    let day =
        Day::monday(&[(hm(9, 0), hm(11, 0))]).with_appointments(&[appointment(mon(9, 0), 30, 15)]);
    assert_eq!(
        day.check(&service(30, 0), mon(9, 30)),
        Err(Rejection::Taken)
    );
    assert!(day.check(&service(30, 0), mon(9, 45)).is_ok());
}

#[test]
fn the_new_buffer_must_not_overlap_an_appointment() {
    // Booked 10:00-10:30. 09:30 + 30m service + 15m buffer reaches 10:15.
    let day =
        Day::monday(&[(hm(9, 0), hm(11, 0))]).with_appointments(&[appointment(mon(10, 0), 30, 0)]);
    assert_eq!(
        day.check(&service(30, 15), mon(9, 30)),
        Err(Rejection::Taken)
    );
    assert!(day.check(&service(30, 15), mon(9, 15)).is_ok());
}

#[test]
fn service_may_end_when_a_busy_item_starts_and_start_when_it_ends() {
    let day = Day::monday(&[(hm(9, 0), hm(11, 0))]).with_blocks(&[block(mon(10, 0), mon(10, 30))]);
    assert!(day.check(&service(30, 0), mon(9, 30)).is_ok());
    assert!(day.check(&service(30, 0), mon(10, 30)).is_ok());
}

#[test]
fn unsorted_overlapping_and_adjacent_busy_items_are_all_respected() {
    let day = Day::monday(&[(hm(9, 0), hm(12, 0))])
        .with_blocks(&[
            block(mon(11, 0), mon(11, 30)),
            block(mon(9, 15), mon(9, 45)),
            block(mon(9, 30), mon(10, 0)),
        ])
        .with_appointments(&[appointment(mon(10, 0), 15, 0)]);
    assert_eq!(
        day.starts(&service(15, 0)),
        mons(&[(9, 0), (10, 15), (10, 30), (10, 45), (11, 30), (11, 45)])
    );
}

#[test]
fn previous_day_appointment_whose_buffer_crosses_midnight_blocks_early_starts() {
    // Sunday 23:30 + 20m service + 30m buffer blocks until Monday 00:20.
    let sunday = date(2026, 3, 1);
    let day = Day::monday(&[(hm(0, 0), hm(1, 0))]).with_appointments(&[appointment(
        local(sunday, 23, 30),
        20,
        30,
    )]);
    assert_eq!(day.starts(&service(15, 0)), mons(&[(0, 30), (0, 45)]));
    assert_eq!(
        day.check(&service(15, 0), mon(0, 15)),
        Err(Rejection::Taken)
    );
}

#[test]
fn next_day_block_reached_by_the_buffer_rejects_late_starts() {
    // The business closes at 23:59; a block starts Tuesday 00:00. A 15m
    // service with a 15m buffer may exceed closing but never into the block.
    let tuesday = date(2026, 3, 3);
    let day = Day::monday(&[(hm(23, 0), hm(23, 59))])
        .with_blocks(&[block(local(tuesday, 0, 0), local(tuesday, 1, 0))]);
    assert_eq!(
        day.starts(&service(15, 15)),
        mons(&[(23, 0), (23, 15), (23, 30)])
    );
    assert_eq!(
        day.check(&service(15, 15), mon(23, 30))
            .map(|a| a.blocked_range()),
        Ok(block(mon(23, 30), local(tuesday, 0, 0)))
    );
    // 23:45 still has room for the service, but its buffer reaches the block.
    let late = Day::monday(&[(hm(23, 0), hm(23, 59))])
        .step(1)
        .with_blocks(&[block(local(tuesday, 0, 0), local(tuesday, 1, 0))]);
    assert_eq!(
        late.check(&service(10, 15), mon(23, 45)),
        Err(Rejection::Taken)
    );
}

#[test]
fn neighbouring_day_items_that_do_not_reach_the_date_have_no_effect() {
    let (sunday, tuesday) = (date(2026, 3, 1), date(2026, 3, 3));
    let day = Day::monday(&[(hm(0, 0), hm(1, 0)), (hm(23, 0), hm(23, 59))])
        .with_appointments(&[appointment(local(sunday, 23, 0), 30, 30)])
        .with_blocks(&[block(local(tuesday, 0, 0), local(tuesday, 1, 0))]);
    // The Sunday appointment ends its buffer exactly at Monday 00:00 and the
    // Tuesday block starts after the last Monday blocked range ends.
    assert_eq!(
        day.starts(&service(15, 0)),
        mons(&[
            (0, 0),
            (0, 15),
            (0, 30),
            (0, 45),
            (23, 0),
            (23, 15),
            (23, 30)
        ])
    );
}

#[test]
fn may_exceed_closing_keeps_the_last_start_and_reserves_its_full_buffer() {
    let day = Day::monday(&[(hm(9, 0), hm(14, 0))]);
    let booked = day.check(&service(30, 15), mon(13, 30)).expect("accepted");
    assert_eq!(booked.blocked_range(), block(mon(13, 30), mon(14, 15)));
    assert_eq!(booked.buffer_after(), mins(15));
}

#[test]
fn may_exceed_closing_reserves_the_buffer_past_closing_time() {
    let day = Day::monday(&[(hm(9, 0), hm(14, 0))]);
    // 13:15 + 30m + 20m reaches 14:05: all 20 minutes are reserved.
    let booked = day.check(&service(30, 20), mon(13, 15)).expect("accepted");
    assert_eq!(booked.blocked_range(), block(mon(13, 15), mon(14, 5)));
    let early = day.check(&service(30, 20), mon(9, 0)).expect("accepted");
    assert_eq!(early.blocked_range(), block(mon(9, 0), mon(9, 50)));
}

#[test]
fn within_working_hours_needs_room_for_the_buffer() {
    let day = Day::monday(&[(hm(9, 0), hm(14, 0))]).buffer_policy(BufferPolicy::WithinWorkingHours);
    assert_eq!(
        day.check(&service(30, 15), mon(13, 30)),
        Err(Rejection::BufferOutsideWorkingHours)
    );
    let booked = day.check(&service(30, 15), mon(13, 15)).expect("accepted");
    assert_eq!(booked.blocked_range(), block(mon(13, 15), mon(14, 0)));
}

#[test]
fn a_buffer_may_run_past_a_shift_end_but_never_into_a_block() {
    // Professional until 14:00 versus professional until 20:00 with a block
    // 14:00-20:00. The asymmetry is intentional: the end of a shift is free
    // time, a block is occupied time stored in the guarded table.
    let opening = [(hm(9, 0), hm(20, 0))];
    let short_shift = Day::on(MONDAY, &opening, &[(hm(9, 0), hm(14, 0))]);
    let blocked = Day::on(MONDAY, &opening, &[(hm(9, 0), hm(20, 0))])
        .with_blocks(&[block(mon(14, 0), mon(20, 0))]);
    let check = |day: &Day, buffer_policy| {
        day.clone()
            .buffer_policy(buffer_policy)
            .check(&service(30, 15), mon(13, 30))
    };
    assert_eq!(
        check(&short_shift, BufferPolicy::MayExceedClosing).map(|a| a.blocked_range()),
        Ok(block(mon(13, 30), mon(14, 15)))
    );
    assert_eq!(
        check(&blocked, BufferPolicy::MayExceedClosing),
        Err(Rejection::Taken)
    );
    for day in [&short_shift, &blocked] {
        assert_eq!(
            check(day, BufferPolicy::WithinWorkingHours),
            Err(Rejection::BufferOutsideWorkingHours)
        );
    }
}

#[test]
fn a_service_never_overlaps_a_block() {
    let day = Day::monday(&[(hm(9, 0), hm(14, 0))]).with_blocks(&[block(mon(10, 50), mon(11, 10))]);
    for start in [mon(10, 30), mon(10, 45), mon(11, 0)] {
        assert_eq!(
            day.check(&service(30, 0), start),
            Err(Rejection::OutsideWorkingHours)
        );
    }
    assert!(day.check(&service(20, 0), mon(10, 30)).is_ok());
}

#[test]
fn a_buffer_running_into_a_block_is_taken() {
    // MayExceedClosing never shrinks the buffer to fit before a block;
    // WithinWorkingHours needs room for the buffer before it.
    let day = Day::monday(&[(hm(9, 0), hm(14, 0))]).with_blocks(&[block(mon(13, 50), mon(14, 0))]);
    assert_eq!(
        day.check(&service(30, 15), mon(13, 15)),
        Err(Rejection::Taken)
    );
    let booked = day.check(&service(30, 5), mon(13, 15)).expect("accepted");
    assert_eq!(booked.blocked_range(), block(mon(13, 15), mon(13, 50)));
    let strict = day.buffer_policy(BufferPolicy::WithinWorkingHours);
    assert_eq!(
        strict.check(&service(30, 15), mon(13, 15)),
        Err(Rejection::BufferOutsideWorkingHours)
    );
}

#[test]
fn deleting_a_block_never_exposes_a_booking_without_its_buffer() {
    // Regression: the buffer used to be cut at a block start and persisted
    // cut, so deleting the block allowed a back-to-back booking with no
    // cleaning time.
    let opening = [(hm(9, 0), hm(20, 0))];
    let haircut = service(30, 10);
    let with_block = Day::monday(&opening).with_blocks(&[block(mon(14, 0), mon(15, 0))]);
    assert_eq!(
        with_block.check(&haircut, mon(13, 30)),
        Err(Rejection::Taken)
    );
    let booked = with_block.check(&haircut, mon(13, 15)).expect("accepted");
    let without_block = Day::monday(&opening).with_appointments(&[booked]);
    assert_eq!(
        without_block.check(&haircut, mon(13, 45)),
        Err(Rejection::Taken)
    );
}

#[test]
fn extending_a_shift_never_exposes_a_booking_without_its_buffer() {
    // Booked at closing time with MayExceedClosing: the snapshot keeps the
    // whole buffer, so a later, longer shift cannot start a booking inside it.
    let opening = [(hm(9, 0), hm(20, 0))];
    let haircut = service(30, 10);
    let short_shift = Day::on(MONDAY, &opening, &[(hm(9, 0), hm(14, 0))]);
    let booked = short_shift.check(&haircut, mon(13, 30)).expect("accepted");
    let extended = Day::monday(&opening).with_appointments(&[booked]);
    assert_eq!(extended.check(&haircut, mon(14, 0)), Err(Rejection::Taken));
    assert!(extended.check(&haircut, mon(14, 15)).is_ok());
}

#[test]
fn blocked_until_stays_on_whole_minutes_when_blocks_have_seconds() {
    // Regression: a block bound with seconds used to leak into the
    // persisted (cut) blocked range.
    let opening = [(hm(9, 0), hm(20, 0))];
    let day = Day::monday(&opening).with_blocks(&[block(
        mon(13, 59)
            .checked_add(jiff::SignedDuration::from_secs(30))
            .expect("in range"),
        mon(15, 0),
    )]);
    let haircut = service(40, 10);
    assert_eq!(day.check(&haircut, mon(13, 15)), Err(Rejection::Taken));
    let starts = day.starts(&haircut);
    assert!(!starts.is_empty());
    for start in starts {
        let booked = day.check(&haircut, start).expect("offered");
        let until = booked.blocked_range().end();
        assert!(until.as_second() % 60 == 0 && until.subsec_nanosecond() == 0);
        assert_eq!(booked.buffer_after(), mins(10));
    }
}

#[test]
fn overlapping_blocks_and_blocks_outside_working_time_are_harmless() {
    let day = Day::monday(&[(hm(9, 0), hm(11, 0))]).with_blocks(&[
        block(mon(7, 0), mon(9, 15)),
        block(mon(9, 30), mon(10, 0)),
        block(mon(9, 45), mon(10, 15)),
        block(mon(10, 45), mon(12, 0)),
    ]);
    assert_eq!(
        day.starts(&service(15, 0)),
        mons(&[(9, 15), (10, 15), (10, 30)])
    );
}

#[test]
fn a_buffer_may_cross_a_break_but_not_an_appointment_after_it() {
    // Working 09:00-10:00 and 10:05-11:00; 30 minute service, 10 minute
    // buffer at 09:30 blocks until 10:10.
    let hours = [(hm(9, 0), hm(10, 0)), (hm(10, 5), hm(11, 0))];
    let free = Day::monday(&hours).step(5);
    let booked = free.check(&service(30, 10), mon(9, 30)).expect("accepted");
    assert_eq!(booked.blocked_range(), block(mon(9, 30), mon(10, 10)));

    let next = appointment(mon(10, 5), 30, 0);
    let busy = Day::monday(&hours).step(5).with_appointments(&[next]);
    assert_eq!(
        busy.check(&service(30, 10), mon(9, 30)),
        Err(Rejection::Taken)
    );

    let strict = Day::monday(&hours)
        .step(5)
        .buffer_policy(BufferPolicy::WithinWorkingHours);
    assert_eq!(
        strict.check(&service(30, 10), mon(9, 30)),
        Err(Rejection::BufferOutsideWorkingHours)
    );
}

// ------------------------------------------- double booking is grid-free (C1)

#[test]
fn an_old_booking_from_another_step_still_blocks_overlapping_starts() {
    // 09:20-09:50 was booked on a 20 minute grid; the policy is now 15.
    let day =
        Day::monday(&[(hm(9, 0), hm(11, 0))]).with_appointments(&[appointment(mon(9, 20), 30, 0)]);
    assert_eq!(
        day.starts(&service(30, 0)),
        mons(&[(10, 0), (10, 15), (10, 30)])
    );
}

#[test]
fn an_old_booking_from_a_moved_opening_still_blocks_overlapping_starts() {
    // Booked 09:10-09:40 when the business opened at 09:10; it now opens at
    // 09:00, so the grid moved by 10 minutes.
    let day =
        Day::monday(&[(hm(9, 0), hm(11, 0))]).with_appointments(&[appointment(mon(9, 10), 30, 0)]);
    assert_eq!(day.starts(&service(30, 0)).first(), Some(&mon(9, 45)));
}

#[test]
fn two_services_with_different_durations_never_overlap() {
    let hours = [(hm(9, 0), hm(12, 0))];
    let haircut = service(30, 5);
    let beard = service(45, 0);
    let first = Day::monday(&hours)
        .check(&beard, mon(9, 15))
        .expect("accepted");
    let day = Day::monday(&hours).with_appointments(&[first]);
    for start in day.starts(&haircut) {
        let second = day
            .check(&haircut, start)
            .expect("offered start is bookable");
        assert!(!second.conflicts_with(&first));
    }
    assert_eq!(day.starts(&haircut).first(), Some(&mon(10, 0)));
}

#[test]
fn stale_reads_on_different_grids_are_caught_by_the_overlap_guard() {
    // Regression (C1): two customers read the same empty day; the policy
    // step changes between both reads. 30m@09:15 (step 15) and 30m@09:20
    // (step 20) are both offered, share no grid row, and overlap. Only the
    // overlap guard on blocked ranges can reject the second insert.
    let hours = [(hm(9, 0), hm(12, 0))];
    let first = Day::monday(&hours)
        .step(15)
        .check(&service(30, 0), mon(9, 15));
    let second = Day::monday(&hours)
        .step(20)
        .check(&service(30, 0), mon(9, 20));
    let (first, second) = (first.expect("offered"), second.expect("offered"));
    assert!(first.conflicts_with(&second));
    // Re-validation with the current agenda also rejects it.
    let current = Day::monday(&hours).step(20).with_appointments(&[first]);
    assert_eq!(
        current.check(&service(30, 0), mon(9, 20)),
        Err(Rejection::Taken)
    );
}

// --------------------------------------------------------- booking window

#[test]
fn min_advance_hides_starts_that_are_too_soon_and_is_inclusive() {
    let day = Day::monday(&[(hm(9, 0), hm(11, 0))]).window(60, A_YEAR);
    // Now 08:50: earliest 09:50, first grid start 10:00.
    assert_eq!(
        day.starts_at(&service(30, 0), mon(8, 50)),
        mons(&[(10, 0), (10, 15), (10, 30)])
    );
    // Now 09:00: earliest 10:00 exactly.
    assert_eq!(
        day.starts_at(&service(30, 0), mon(9, 0)).first(),
        Some(&mon(10, 0))
    );
    assert_eq!(
        day.bookable()
            .check_start(&service(30, 0), mon(9, 1), mon(10, 0)),
        Err(Rejection::TooSoon)
    );
}

#[test]
fn past_starts_are_never_offered() {
    let day = Day::monday(&[(hm(9, 0), hm(11, 0))]);
    assert_eq!(
        day.starts_at(&service(30, 0), mon(10, 15)),
        mons(&[(10, 15), (10, 30)])
    );
    assert_eq!(day.starts_at(&service(30, 0), mon(12, 0)), vec![]);
}

#[test]
fn a_date_before_today_offers_nothing() {
    let day = Day::monday(&[(hm(9, 0), hm(11, 0))]);
    assert_eq!(
        day.starts_at(&service(30, 0), local(date(2026, 3, 3), 8, 0)),
        vec![]
    );
}

#[test]
fn max_advance_bound_is_inclusive_even_with_an_off_grid_now() {
    // Now 08:07: 113 minutes ahead is exactly 10:00, 112 minutes is 09:59.
    let hours = [(hm(9, 0), hm(11, 0))];
    let inclusive = Day::monday(&hours).window(0, 113);
    assert_eq!(
        inclusive.starts_at(&service(30, 0), mon(8, 7)),
        mons(&[(9, 0), (9, 15), (9, 30), (9, 45), (10, 0)])
    );
    let shorter = Day::monday(&hours).window(0, 112);
    assert_eq!(
        shorter.starts_at(&service(30, 0), mon(8, 7)).last(),
        Some(&mon(9, 45))
    );
    assert_eq!(
        shorter
            .bookable()
            .check_start(&service(30, 0), mon(8, 7), mon(10, 0)),
        Err(Rejection::TooFarAhead)
    );
}

#[test]
fn huge_advances_saturate_instead_of_overflowing() {
    let max = jiff::SignedDuration::MAX;
    let mut day = Day::monday(&[(hm(9, 0), hm(10, 0))]);
    day.calendar.policy =
        BookingPolicy::new(mins(30), max, max, BufferPolicy::MayExceedClosing).expect("valid");
    assert_eq!(day.starts_at(&service(30, 0), mon(8, 0)), vec![]);
    day.calendar.policy =
        BookingPolicy::new(mins(30), mins(0), max, BufferPolicy::MayExceedClosing).expect("valid");
    assert_eq!(
        day.starts_at(&service(30, 0), mon(8, 0)),
        mons(&[(9, 0), (9, 30)])
    );
}

#[test]
fn huge_services_never_fit() {
    let day = Day::monday(&[(hm(9, 0), hm(10, 0))]);
    let huge = ServiceTiming::new(jiff::SignedDuration::from_hours(24 * 365 * 9000), mins(0))
        .expect("valid");
    assert_eq!(day.starts(&huge), vec![]);
    let huge_buffer =
        ServiceTiming::new(mins(30), jiff::SignedDuration::from_hours(24 * 365 * 9000))
            .expect("valid");
    assert_eq!(
        day.check(&huge_buffer, mon(9, 0)),
        Err(Rejection::BufferOutsideWorkingHours)
    );
}

#[test]
fn checking_an_instant_near_the_end_of_time_is_rejected_cleanly() {
    let day = Day::monday(&[(hm(9, 0), hm(10, 0))]).window(0, 0);
    let now = Timestamp::MAX;
    assert_eq!(
        day.bookable()
            .check_start(&service(30, 0), now, Timestamp::MAX),
        Err(Rejection::OutsideWorkingHours)
    );
}

// ------------------------------------------------------------- rejections

#[test]
fn a_start_on_another_date_is_outside_working_hours() {
    let day = Day::monday(&[(hm(9, 0), hm(10, 0))]);
    assert_eq!(
        day.check(&service(30, 0), local(date(2026, 3, 3), 9, 0)),
        Err(Rejection::OutsideWorkingHours)
    );
}

#[test]
fn rejections_explain_themselves() {
    let cases = [
        (Rejection::TooSoon, "the start is too soon"),
        (Rejection::TooFarAhead, "the start is too far ahead"),
        (
            Rejection::OutsideWorkingHours,
            "the service does not fit in working hours",
        ),
        (
            Rejection::BufferOutsideWorkingHours,
            "the buffer after the service does not fit in working hours",
        ),
        (Rejection::OffGrid, "the start is not on the booking grid"),
        (Rejection::Taken, "the time is already taken"),
    ];
    for (rejection, message) in cases {
        assert_eq!(rejection.to_string(), message);
    }
}

#[test]
fn the_booked_appointment_snapshots_the_service() {
    let day = Day::monday(&[(hm(9, 0), hm(12, 0))]);
    let booked = day.check(&service(45, 10), mon(9, 30)).expect("accepted");
    assert_eq!(booked.service_range(), block(mon(9, 30), mon(10, 15)));
    assert_eq!(booked.blocked_range(), block(mon(9, 30), mon(10, 25)));
}

#[test]
fn date_of_uses_the_business_time_zone() {
    let day = Day::monday(&[]);
    // 23:30Z on Monday is 00:30 on Tuesday in Madrid.
    assert_eq!(
        day.calendar.date_of(ts("2026-03-02T23:30:00Z")),
        date(2026, 3, 3)
    );
    assert_eq!(day.calendar.date_of(mon(9, 0)), MONDAY);
}

#[test]
fn booked_time_counts_service_time_of_the_calendar_day() {
    let tuesday = date(2026, 3, 3);
    let day = Day::monday(&[(hm(9, 0), hm(12, 0))]).with_appointments(&[
        appointment(mon(9, 0), 30, 15),  // 30 minutes, buffer not counted
        appointment(mon(11, 45), 30, 0), // 30 minutes, even past closing
        appointment(local(tuesday, 9, 0), 60, 0), // other day
    ]);
    assert_eq!(day.bookable().booked_time(), mins(60));
    assert_eq!(
        Day::monday(&[(hm(9, 0), hm(12, 0))])
            .bookable()
            .booked_time(),
        mins(0)
    );
}

#[test]
fn booked_time_counts_appointments_outside_the_current_working_time() {
    // Regression: an appointment 17:00-18:00 kept after the shift was cut
    // to end at 16:00 still loads the professional.
    let opening = [(hm(9, 0), hm(20, 0))];
    let day = Day::on(MONDAY, &opening, &[(hm(9, 0), hm(16, 0))])
        .with_appointments(&[appointment(mon(17, 0), 60, 0)]);
    assert_eq!(day.bookable().booked_time(), mins(60));
}

#[test]
fn booked_time_is_clipped_to_the_calendar_day_in_the_business_time_zone() {
    // 23:30 Monday to 00:30 Tuesday: 30 minutes belong to Monday.
    let late =
        Day::monday(&[(hm(9, 0), hm(12, 0))]).with_appointments(&[appointment(mon(23, 30), 60, 0)]);
    assert_eq!(late.bookable().booked_time(), mins(30));
    // 23:30 Sunday to 00:30 Monday: 30 minutes belong to Monday.
    let early = Day::monday(&[(hm(9, 0), hm(12, 0))]).with_appointments(&[appointment(
        after(mon(0, 0), -30),
        60,
        0,
    )]);
    assert_eq!(early.bookable().booked_time(), mins(30));
}

#[test]
fn booked_time_follows_dst_day_lengths() {
    // An appointment covering the whole local day and one hour on each side
    // counts 25 hours on the fall-back day and 23 on the spring-forward day.
    for (day, hours) in [(FALL_BACK, 25), (SPRING_FORWARD, 23)] {
        let midnight = local(day, 0, 0);
        let whole_day = appointment(after(midnight, -60), (hours + 2) * 60, 0);
        let fixture = Day::on(day, &[(hm(9, 0), hm(12, 0))], &[(hm(9, 0), hm(12, 0))])
            .with_appointments(&[whole_day]);
        assert_eq!(fixture.bookable().booked_time(), mins(hours * 60), "{day}");
    }
}

// ---------------------------------------------------------- midnight & DST

#[test]
fn a_day_ending_at_23_59_loses_its_last_minute() {
    // Known limitation: 24:00 cannot be expressed, so a 30 minute service
    // cannot start at 23:30.
    let day = Day::monday(&[(hm(23, 0), hm(23, 59))]).step(30);
    assert_eq!(day.starts(&service(30, 0)), mons(&[(23, 0)]));
}

fn sunday(
    day: jiff::civil::Date,
    open: (i8, i8),
    close: (i8, i8),
    step: i64,
    duration: i64,
) -> Vec<Timestamp> {
    let hours = [(hm(open.0, open.1), hm(close.0, close.1))];
    Day::on(day, &hours, &hours)
        .step(step)
        .starts(&service(duration, 0))
}

fn utc(literals: &[&str]) -> Vec<Timestamp> {
    literals.iter().map(|s| ts(s)).collect()
}

#[test]
fn spring_forward_day_skips_the_missing_hour() {
    // 00:00-05:00 local is 23:00Z-03:00Z: four real hours, eight starts.
    assert_eq!(
        sunday(SPRING_FORWARD, (0, 0), (5, 0), 30, 30),
        utc(&[
            "2026-03-28T23:00:00Z", // 00:00 CET
            "2026-03-28T23:30:00Z", // 00:30 CET
            "2026-03-29T00:00:00Z", // 01:00 CET
            "2026-03-29T00:30:00Z", // 01:30 CET
            "2026-03-29T01:00:00Z", // 03:00 CEST
            "2026-03-29T01:30:00Z", // 03:30 CEST
            "2026-03-29T02:00:00Z", // 04:00 CEST
            "2026-03-29T02:30:00Z", // 04:30 CEST
        ])
    );
}

#[test]
fn opening_inside_the_spring_gap_anchors_the_grid_when_the_gap_ends() {
    assert_eq!(
        sunday(SPRING_FORWARD, (2, 30), (4, 0), 30, 30),
        utc(&["2026-03-29T01:00:00Z", "2026-03-29T01:30:00Z"])
    );
}

#[test]
fn after_a_spring_gap_wall_clock_starts_shift_by_the_offset_change_modulo_the_step() {
    // Opening 01:00 CET with a 45 minute step: 01:00, 01:45 CET, then the
    // next absolute step is 02:30 CET = 03:30 CEST.
    assert_eq!(
        sunday(SPRING_FORWARD, (1, 0), (4, 0), 45, 30),
        utc(&[
            "2026-03-29T00:00:00Z", // 01:00 CET
            "2026-03-29T00:45:00Z", // 01:45 CET
            "2026-03-29T01:30:00Z", // 03:30 CEST
        ])
    );
}

#[test]
fn fall_back_day_offers_the_repeated_hour_twice() {
    assert_eq!(
        sunday(FALL_BACK, (1, 0), (4, 0), 30, 30),
        utc(&[
            "2026-10-24T23:00:00Z", // 01:00 CEST
            "2026-10-24T23:30:00Z", // 01:30 CEST
            "2026-10-25T00:00:00Z", // 02:00 CEST
            "2026-10-25T00:30:00Z", // 02:30 CEST
            "2026-10-25T01:00:00Z", // 02:00 CET
            "2026-10-25T01:30:00Z", // 02:30 CET
            "2026-10-25T02:00:00Z", // 03:00 CET
            "2026-10-25T02:30:00Z", // 03:30 CET
        ])
    );
}

#[test]
fn fall_back_day_keeps_uniform_spacing_with_odd_steps() {
    // With a 25 minute step a wall-clock grid would put 02:55 CEST and
    // 02:05 CET only 10 minutes apart; the absolute grid never does.
    let starts = sunday(FALL_BACK, (0, 0), (6, 0), 25, 20);
    assert_eq!(starts.len(), 17); // 420 minutes: starts at 0, 25, ..., 400.
    assert!(
        starts
            .windows(2)
            .all(|p| p[1].duration_since(p[0]) == mins(25))
    );
}

#[test]
fn opening_inside_the_fall_back_fold_starts_at_its_first_occurrence() {
    // 02:30 is ambiguous: the earlier instant (CEST, 00:30Z) is used.
    assert_eq!(
        sunday(FALL_BACK, (2, 30), (4, 0), 60, 60).first(),
        Some(&ts("2026-10-25T00:30:00Z"))
    );
}

#[test]
fn closing_inside_the_fall_back_fold_closes_at_its_first_occurrence() {
    // [01:00, 02:30) ends at 02:30 CEST (00:30Z): 90 real minutes.
    assert_eq!(
        sunday(FALL_BACK, (1, 0), (2, 30), 30, 30),
        utc(&[
            "2026-10-24T23:00:00Z",
            "2026-10-24T23:30:00Z",
            "2026-10-25T00:00:00Z",
        ])
    );
}

// ------------------------------------------------------------------ errors

#[test]
fn unresolvable_dates_are_reported() {
    // Timestamp::MAX is 9999-12-30T22:00:00.999999999Z.
    let day = date(9999, 12, 30);
    let calendar = |opening: &[(jiff::civil::Time, jiff::civil::Time)]| BusinessCalendar {
        time_zone: TimeZone::UTC,
        opening_hours: schedule(day.weekday(), opening),
        policy: policy(15, BufferPolicy::MayExceedClosing),
    };
    let resolvable = [(hm(21, 0), hm(21, 30))];
    let unresolvable = [(hm(21, 0), hm(23, 0))];
    let shifts = schedule(day.weekday(), &unresolvable);
    let agenda = ProfessionalAgenda {
        schedule: &shifts,
        appointments: &[],
        blocks: &[],
    };
    // The business opening hours fail first, then the professional's shifts.
    for opening in [&unresolvable, &resolvable] {
        assert!(matches!(
            BookableDay::new(&calendar(opening), &agenda, day),
            Err(ScheduleError::Unresolvable { date, .. }) if date == day
        ));
    }
}

// ----------------------------------------------------- any professional

fn candidate(id: u32, offers_service: bool, day: &Day) -> Candidate<'_, u32> {
    Candidate {
        id,
        offers_service,
        agenda: day.agenda(),
    }
}

#[test]
fn any_professional_lists_each_start_once_with_ranked_professionals() {
    let opening = [(hm(9, 0), hm(11, 0))];
    // Ana (id 2): idle. Bea (id 1): 30 minutes booked. Carla (id 3): idle, later shift.
    let ana = Day::monday(&opening);
    let bea = Day::monday(&opening).with_appointments(&[appointment(mon(10, 30), 30, 0)]);
    let carla = Day::on(MONDAY, &opening, &[(hm(10, 0), hm(11, 0))]);
    let calendar = ana.calendar.clone();
    let candidates = [
        candidate(1, true, &bea),
        candidate(2, true, &ana),
        candidate(3, true, &carla),
    ];
    let slots = any_professional_slots(
        &calendar,
        &candidates,
        &service(30, 0),
        ts("2026-01-01T00:00:00Z"),
        MONDAY,
    )
    .expect("resolvable");
    let expected = [
        ((9, 0), vec![2, 1]),
        ((9, 15), vec![2, 1]),
        ((9, 30), vec![2, 1]),
        ((9, 45), vec![2, 1]),
        ((10, 0), vec![2, 3, 1]),
        ((10, 15), vec![2, 3]),
        ((10, 30), vec![2, 3]),
    ];
    let expected: Vec<_> = expected
        .into_iter()
        .map(|((h, m), professionals)| OpenSlot {
            start: mon(h, m),
            professionals,
        })
        .collect();
    assert_eq!(slots, expected);
}

#[test]
fn any_professional_never_offers_ineligible_professionals() {
    let opening = [(hm(9, 0), hm(10, 0))];
    let colorist = Day::monday(&opening);
    let barber = Day::on(MONDAY, &opening, &[(hm(9, 30), hm(10, 0))]);
    let candidates = [candidate(7, false, &colorist), candidate(8, true, &barber)];
    let slots = any_professional_slots(
        &colorist.calendar,
        &candidates,
        &service(30, 0),
        ts("2026-01-01T00:00:00Z"),
        MONDAY,
    )
    .expect("resolvable");
    assert_eq!(
        slots,
        vec![OpenSlot {
            start: mon(9, 30),
            professionals: vec![8],
        }]
    );
}

#[test]
fn any_professional_ties_are_broken_by_id() {
    let opening = [(hm(9, 0), hm(9, 30))];
    let a = Day::monday(&opening);
    let candidates = [
        candidate(9, true, &a),
        candidate(4, true, &a),
        candidate(6, true, &a),
    ];
    let slots = any_professional_slots(
        &a.calendar,
        &candidates,
        &service(30, 0),
        ts("2026-01-01T00:00:00Z"),
        MONDAY,
    )
    .expect("resolvable");
    assert_eq!(slots[0].professionals, vec![4, 6, 9]);
}

#[test]
fn any_professional_rejects_duplicated_candidate_ids() {
    // Regression: a repeated id used to be offered twice in one slot.
    let a = Day::monday(&[(hm(9, 0), hm(9, 30))]);
    let candidates = [
        candidate(1, true, &a),
        candidate(2, false, &a),
        candidate(1, true, &a),
    ];
    let result = any_professional_slots(
        &a.calendar,
        &candidates,
        &service(30, 0),
        ts("2026-01-01T00:00:00Z"),
        MONDAY,
    );
    let err = result.expect_err("duplicated id");
    assert_eq!(err, AnyProfessionalError::DuplicateCandidate { index: 2 });
    assert_eq!(
        err.to_string(),
        "candidate at position 2 repeats the id of an earlier candidate"
    );
}

#[test]
fn any_professional_reports_unresolvable_dates() {
    let last = date(9999, 12, 31);
    let hours = schedule(last.weekday(), &[(hm(10, 0), hm(11, 0))]);
    let calendar = BusinessCalendar {
        time_zone: TimeZone::UTC,
        opening_hours: hours.clone(),
        policy: policy(15, BufferPolicy::MayExceedClosing),
    };
    let candidates = [Candidate {
        id: 1,
        offers_service: true,
        agenda: ProfessionalAgenda {
            schedule: &hours,
            appointments: &[],
            blocks: &[],
        },
    }];
    assert!(matches!(
        any_professional_slots(
            &calendar,
            &candidates,
            &service(30, 0),
            Timestamp::UNIX_EPOCH,
            last
        ),
        Err(AnyProfessionalError::Schedule(
            ScheduleError::Unresolvable { .. }
        ))
    ));
}
