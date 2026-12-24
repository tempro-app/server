//! Days off: what they do to bookings, and what they count and keep.

use jiff::Timestamp;
use jiff::civil::{Date, Time, Weekday, date, time};
use tempro_core::{
    BookRequest, BusinessTimeZone, Collection, ConfigurationChange as Change, DailyInterval,
    DayOff, DayOffReason, LimitError, Rejection, StorageError, TenantId, WeeklySchedule,
};

use super::support::business::{Configured, business, change, configuration, day_off};
use super::support::{DAY, Fixture, Store, at, mins, now, range, ts};

const TUESDAY: Date = date(2030, 3, 5);

/// Nothing can start then.
fn closed() -> StorageError {
    StorageError::Rejected(Rejection::OutsideWorkingHours)
}

/// Stores the day off and returns the appointments it affects.
async fn add<S: Store>(store: &S, tenant: TenantId, day_off: &DayOff, now: Timestamp) -> u64 {
    let day_off = day_off.clone();
    let changed = change(store, tenant, Change::AddDayOff { day_off, now }).await;
    changed.affected_appointments
}

/// A booking computed from the configuration as it is now.
async fn request<S: Store>(
    store: &S,
    b: &Configured,
    start: Timestamp,
    who: &[usize],
) -> BookRequest {
    let loaded = b.load(store).await;
    let config = |index: &usize| {
        let id = b.fixture.id(*index);
        let member = loaded.staff.iter().find(|m| m.professional.id == id);
        member.expect("member").config()
    };
    BookRequest {
        calendar: loaded.calendar(),
        candidates: who.iter().map(config).collect(),
        ..b.fixture.book(start, who)
    }
}

pub(super) async fn nothing_is_booked_on_a_day_off<S: Store>(store: S) {
    let b = business(&store, 2).await;
    let tenant = b.fixture.tenant;
    let (monday, tuesday) = (at(9, 0), at(9, 0) + mins(24 * 60));
    let booked = request(&store, &b, tuesday, &[0]).await;
    let booked = store.book(booked).await.expect("book").appointment.id;

    // Computed before the day off, stored after it.
    let late = request(&store, &b, monday, &[0]).await;
    let vacation = day_off(Some(b.fixture.id(0)), DAY, DAY);
    assert_eq!(add(&store, tenant, &vacation, now()).await, 0);
    let stale = store.book(late).await;
    assert!(matches!(
        stale,
        Err(StorageError::StaleConfiguration { .. })
    ));

    let first = request(&store, &b, monday, &[0]).await;
    assert_eq!(store.book(first.clone()).await, Err(closed()));
    // Nor is one moved there.
    let mut moved = b.fixture.reschedule(booked, 0, monday);
    moved.calendar = first.calendar.clone();
    moved.staff = first.candidates[0].clone();
    assert_eq!(store.reschedule(moved).await, Err(closed()));
    // "Any professional" gets the one who works.
    let any = request(&store, &b, monday, &[0, 1]).await;
    let any = store.book(any).await.expect("book");
    assert_eq!(any.appointment.staff, b.fixture.id(1));

    // The whole business: nobody works. The day after is as it was.
    let holiday = day_off(None, DAY, DAY);
    assert_eq!(add(&store, tenant, &holiday, now()).await, 1);
    let any = request(&store, &b, at(12, 0), &[0, 1]).await;
    assert_eq!(store.book(any).await, Err(closed()));
    let next = request(&store, &b, tuesday, &[1]).await;
    store.book(next).await.expect("the day after");

    // Removed: both can be booked again.
    for id in [holiday.id, vacation.id] {
        change(&store, tenant, Change::RemoveDayOff(id)).await;
    }
    store
        .book(request(&store, &b, monday, &[0]).await)
        .await
        .expect("book");
    assert!(configuration(&store, tenant).await.days_off.is_empty());
}

pub(super) async fn a_day_off_counts_the_appointments_that_stay_on_it<S: Store>(store: S) {
    let b = business(&store, 2).await;
    let f = &b.fixture;
    let day = mins(24 * 60);
    // Noon on Monday, and the first and last appointments of the range.
    let now = at(12, 0);
    let mut stored = Vec::new();
    for (start, who) in [
        (at(8, 0), 0),
        (at(12, 0), 0),
        (at(12, 30), 0),
        (at(19, 30) + day, 0),
        (at(8, 0) + day + day, 0),
        (at(13, 0), 1),
        (at(14, 0), 0),
    ] {
        let booked = store.book(f.book(start, &[who])).await.expect("book");
        stored.push(booked.appointment.id);
    }
    store.cancel(f.cancel(stored[6])).await.expect("cancel");
    let block = super::block(f, (17, 0), (18, 0));
    store.create_block(block).await.expect("block");
    let before = b.load(&store).await;

    // 08:00 has passed and 12:00 has begun: only 12:30 and Tuesday are left.
    let vacation = day_off(Some(f.id(0)), DAY, TUESDAY);
    assert_eq!(add(&store, f.tenant, &vacation, now).await, 2);
    let holiday = day_off(None, DAY, TUESDAY);
    assert_eq!(add(&store, f.tenant, &holiday, now).await, 3);
    // Also those of somebody who was deactivated.
    let mut member = before.staff[0].professional.clone();
    member.id = f.id(1);
    member.active = false;
    change(&store, f.tenant, Change::ReplaceProfessional(member)).await;
    assert_eq!(
        add(&store, f.tenant, &day_off(None, DAY, DAY), now).await,
        2
    );

    // Every appointment is where it was.
    let agendas = store.load_agendas(f.tenant, vec![f.id(0), f.id(1)], Fixture::window());
    let agendas = agendas.await.expect("agendas");
    let counts: Vec<_> = agendas.iter().map(|a| a.appointments.len()).collect();
    assert_eq!(counts, [5, 1]);
}

/// The days are those of the business, also when its clock changes.
pub(super) async fn the_days_are_those_of_the_time_zone_of_the_business<S: Store>(store: S) {
    let b = business(&store, 1).await;
    let f = &b.fixture;
    let sunday = date(2030, 3, 31);
    // 23 hours long: from 23:00Z on Saturday to 22:00Z.
    let (first, after) = (ts("2030-03-30T23:00:00Z"), ts("2030-03-31T22:00:00Z"));
    let mut hours = WeeklySchedule::new();
    for weekday in [Weekday::Saturday, Weekday::Sunday] {
        let day = DailyInterval::new(Time::midnight(), time(23, 59, 0, 0));
        let added = hours.add_interval(weekday, day.expect("interval"));
        added.expect("added");
    }
    // Only the days off are in Madrid: here it is open day and night.
    for start in [first - mins(30), first, after - mins(30), after] {
        let mut request = f.book(start, &[0]);
        request.calendar.opening_hours = hours.clone();
        request.candidates[0].schedule = hours.clone();
        store.book(request).await.expect("book");
    }
    let mut settings = b.settings.clone();
    settings.time_zone = BusinessTimeZone::new("Europe/Madrid").expect("zone");
    let saved = store.save_settings(f.tenant, settings).await;
    saved.expect("settings");
    let vacation = day_off(Some(f.id(0)), sunday, sunday);
    assert_eq!(add(&store, f.tenant, &vacation, now()).await, 2);

    // It ends when Sunday does there, and not before.
    let removed = change(&store, f.tenant, Change::RemoveDayOff(vacation.id)).await;
    let step = |now| Change::AddDayOff {
        day_off: vacation.clone(),
        now,
    };
    let refused = store.change_configuration(f.tenant, removed.version, step(after));
    let ended = StorageError::LimitExceeded(LimitError::DayOffEnded);
    assert_eq!(refused.await, Err(ended));
    let last = store.change_configuration(f.tenant, removed.version, step(after - mins(1)));
    last.await.expect("still that day");
}

pub(super) async fn days_off_round_trip_and_the_public_side_gets_no_reason<S: Store>(store: S) {
    let b = business(&store, 2).await;
    let tenant = b.fixture.tenant;
    let mut vacation = day_off(Some(b.fixture.id(1)), DAY, date(2031, 3, 4));
    vacation.reason = Some(DayOffReason::new(&"ñ".repeat(200)).expect("reason"));
    let (holiday, begun) = (
        day_off(None, TUESDAY, TUESDAY),
        day_off(None, date(2029, 12, 31), DAY),
    );
    for day_off in [&vacation, &holiday, &begun] {
        add(&store, tenant, day_off, now()).await;
    }
    let stored = configuration(&store, tenant).await;
    // By their first day.
    assert_eq!(
        stored.days_off,
        [begun.clone(), vacation.clone(), holiday.clone()]
    );
    let public = b.load(&store).await;
    assert_eq!(public, stored.business);
    assert_eq!(public.closed_days, [begun.days, holiday.days]);
    let days_off = public
        .staff
        .iter()
        .map(|m| (m.professional.id, m.days_off.clone()));
    let mut expected = [
        (b.fixture.id(0), vec![]),
        (b.fixture.id(1), vec![vacation.days]),
    ];
    expected.sort_by_key(|(id, _)| *id);
    assert_eq!(days_off.collect::<Vec<_>>(), expected);
}

/// Each new day off sweeps those that ended, so they never pile up.
pub(super) async fn days_off_that_ended_are_removed_by_the_next_one<S: Store>(store: S) {
    let (b, other) = (business(&store, 1).await, business(&store, 0).await);
    let tenant = b.fixture.tenant;
    let short = day_off(Some(b.fixture.id(0)), DAY, DAY);
    let long = day_off(None, DAY, TUESDAY);
    for (tenant, day_off) in [
        (tenant, &short),
        (tenant, &long),
        (other.fixture.tenant, &day_off(None, DAY, DAY)),
    ] {
        add(&store, tenant, day_off, now()).await;
    }
    let tuesday = at(9, 0) + mins(24 * 60);
    let new = day_off(None, TUESDAY, date(2030, 3, 6));
    add(&store, tenant, &new, tuesday).await;
    let stored = configuration(&store, tenant).await.days_off;
    assert_eq!(stored, [long, new]);
    let theirs = configuration(&store, other.fixture.tenant).await;
    assert_eq!(theirs.days_off.len(), 1, "of another business");
}

pub(super) async fn a_business_has_a_limited_number_of_days_off<S: Store>(store: S) {
    let b = business(&store, 1).await;
    let tenant = b.fixture.tenant;
    let mut version = configuration(&store, tenant).await.version;
    let mut change = async |last: Date, now| {
        let day_off = day_off(None, DAY, last);
        let step = Change::AddDayOff { day_off, now };
        let changed = store.change_configuration(tenant, version, step).await?;
        version = changed.version;
        Ok::<_, StorageError>(())
    };
    for n in 0..Collection::DaysOff.max() {
        // Half of them end on the first day.
        let last = if n % 2 == 0 { DAY } else { TUESDAY };
        change(last, now()).await.expect("add");
    }
    let full = StorageError::LimitExceeded(LimitError::Full(Collection::DaysOff));
    assert_eq!(change(DAY, now()).await, Err(full));
    // Those that ended do not count.
    let tuesday = at(9, 0) + mins(24 * 60);
    change(TUESDAY, tuesday).await.expect("room again");
}

/// Bookings and a day off at the same time: each booking is either counted by
/// the day off or refused because of it.
pub(super) async fn no_booking_slips_past_a_new_day_off<S: Store>(store: S) {
    for whole_business in [true, false] {
        let b = business(&store, 2).await;
        let f = &b.fixture;
        let staff = (!whole_business).then(|| f.id(0));
        let bookings: Vec<_> = (0..16_i8)
            .map(|n| {
                let (store, b) = (store.clone(), b.clone());
                let who = if whole_business {
                    usize::from(n % 2 == 0)
                } else {
                    0
                };
                tokio::spawn(async move {
                    let start = at(9, 0) + mins(i64::from(n) * 30);
                    loop {
                        let request = request(&store, &b, start, &[who]).await;
                        match store.book(request).await {
                            Ok(_) => return true,
                            Err(StorageError::StaleConfiguration { .. }) => {}
                            Err(error) => {
                                assert_eq!(error, closed());
                                return false;
                            }
                        }
                    }
                })
            })
            .collect();
        let affected = add(&store, f.tenant, &day_off(staff, DAY, DAY), now()).await;
        let mut booked = 0;
        for booking in bookings {
            booked += u64::from(booking.await.expect("task"));
        }
        assert_eq!(booked, affected);
        let agendas = store.load_agendas(f.tenant, vec![f.id(0), f.id(1)], Fixture::window());
        let stored = agendas.await.expect("agendas");
        let stored: usize = stored.iter().map(|a| a.appointments.len()).sum();
        assert_eq!(u64::try_from(stored), Ok(affected));
    }
}

/// A day off neither hides nor removes blocks.
pub(super) async fn blocks_and_days_off_live_side_by_side<S: Store>(store: S) {
    let b = business(&store, 1).await;
    let f = &b.fixture;
    let vacation = day_off(Some(f.id(0)), DAY, DAY);
    add(&store, f.tenant, &vacation, now()).await;
    let block = super::block(f, (9, 0), (10, 0));
    store.create_block(block).await.expect("block");
    change(&store, f.tenant, Change::RemoveDayOff(vacation.id)).await;
    let agendas = store.load_agendas(f.tenant, vec![f.id(0)], Fixture::window());
    let blocks = agendas.await.expect("agendas").remove(0).blocks;
    assert_eq!(blocks, [range(at(9, 0), at(10, 0))]);
}
