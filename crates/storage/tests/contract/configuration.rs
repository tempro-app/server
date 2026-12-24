//! Changing the configuration from the panel: versions, limits and unknown
//! ids. Days off have their own module.

use jiff::civil::{Weekday, time};
use tempro_core::{
    Collection, ConfigurationChange as Change, DailyInterval, DayOffId, LimitError, Professional,
    Service, ServiceId, StaffId, StorageError, TenantId, WeeklySchedule,
};
use uuid::Uuid;

use super::support::business::{
    Configured, business, change, configuration, day_off, haircut, professional,
};
use super::support::{DAY, Store, fixture, now, service, weekly};

fn stranger() -> Professional {
    professional(StaffId::new(Uuid::new_v4()), "Luis", &[])
}

/// One change of each kind, all possible on `b` and none on another business.
fn one_of_each(b: &Configured, holiday: DayOffId) -> Vec<Change> {
    let (service, member) = (b.service.clone(), b.fixture.id(0));
    vec![
        Change::ReplaceService(Service {
            price_minor: 1,
            ..service.clone()
        }),
        Change::ReplaceProfessional(professional(member, "Eva", &[service.id])),
        Change::AddProfessional(professional(stranger().id, "Luis", &[service.id])),
        Change::AddDayOff {
            day_off: day_off(Some(member), DAY, DAY),
            now: now(),
        },
        Change::RemoveDayOff(holiday),
    ]
}

/// The same, plus those that need nothing of the business.
fn every_kind(b: &Configured, holiday: DayOffId) -> Vec<Change> {
    let mut changes = one_of_each(b, holiday);
    changes.push(Change::AddService(haircut()));
    changes.push(Change::ReplaceHours(weekly(10, 12)));
    changes
}

pub(super) async fn every_change_is_stored<S: Store>(store: S) {
    let b = business(&store, 1).await;
    let tenant = b.fixture.tenant;

    let added = Service {
        name: tempro_core::DisplayName::new("Afeitado").expect("name"),
        active: false,
        ..haircut()
    };
    change(&store, tenant, Change::AddService(added.clone())).await;
    let replaced = Service {
        timing: service(45, 10),
        price_minor: 2_000,
        active: false,
        ..b.service.clone()
    };
    change(&store, tenant, Change::ReplaceService(replaced.clone())).await;

    let mut newcomer = professional(stranger().id, "Luis", &[added.id, b.service.id]);
    newcomer.active = false;
    change(&store, tenant, Change::AddProfessional(newcomer.clone())).await;
    let mut member = professional(b.fixture.id(0), "Eva", &[added.id]);
    member.shifts = weekly(9, 10);
    change(&store, tenant, Change::ReplaceProfessional(member.clone())).await;
    change(&store, tenant, Change::ReplaceHours(weekly(10, 12))).await;

    let stored = configuration(&store, tenant).await;
    // By name.
    assert_eq!(stored.business.services, [added, replaced]);
    let mut settings = b.settings.clone();
    settings.opening_hours = weekly(10, 12);
    assert_eq!(stored.business.settings, settings, "nothing else changed");
    let mut expected = [member, newcomer];
    expected.sort_by_key(|professional| professional.id);
    let staff = stored.business.staff.iter().map(|m| m.professional.clone());
    assert_eq!(staff.collect::<Vec<_>>(), expected);
    // What the customers get is the same.
    assert_eq!(b.load(&store).await, stored.business);
}

pub(super) async fn every_write_counts_the_version_up<S: Store>(store: S) {
    let b = business(&store, 1).await;
    let (tenant, member) = (b.fixture.tenant, b.fixture.id(0));
    let holiday = day_off(None, DAY, DAY);
    let add = Change::AddDayOff {
        day_off: holiday.clone(),
        now: now(),
    };
    change(&store, tenant, add).await;
    for step in every_kind(&b, holiday.id) {
        let before = configuration(&store, tenant).await.version;
        let changed = store.change_configuration(tenant, before, step.clone());
        let changed = changed.await.expect("change");
        assert_eq!(changed.version, before + 1, "{step:?}");
        assert_eq!(changed.affected_appointments, 0, "{step:?}");
        assert_eq!(configuration(&store, tenant).await.version, before + 1);
    }

    // What the operator and the demo data write.
    let version = configuration(&store, tenant).await.version;
    let settings = b.settings.clone();
    store.save_settings(tenant, settings).await.expect("save");
    assert_eq!(configuration(&store, tenant).await.version, version + 1);
    let service = b.service.clone();
    store.save_service(tenant, service).await.expect("save");
    assert_eq!(configuration(&store, tenant).await.version, version + 2);
    let same = professional(member, "Marta", &[]);
    store.save_professional(tenant, same).await.expect("save");
    assert_eq!(configuration(&store, tenant).await.version, version + 3);
    let bumped = store.bump_config_version(tenant, member).await;
    bumped.expect("bump");
    assert_eq!(configuration(&store, tenant).await.version, version + 4);
}

pub(super) async fn a_change_based_on_another_version_writes_nothing<S: Store>(store: S) {
    let b = business(&store, 1).await;
    let tenant = b.fixture.tenant;
    let holiday = day_off(None, DAY, DAY);
    let add = Change::AddDayOff {
        day_off: holiday.clone(),
        now: now(),
    };
    change(&store, tenant, add).await;
    let before = configuration(&store, tenant).await;
    for step in every_kind(&b, holiday.id) {
        for version in [0, before.version - 1, before.version + 1, u64::MAX] {
            let refused = store.change_configuration(tenant, version, step.clone());
            let refused = refused.await;
            assert_eq!(refused, Err(StorageError::StaleVersion), "{step:?}");
        }
    }
    assert_eq!(configuration(&store, tenant).await, before);
}

pub(super) async fn of_the_changes_based_on_one_version_exactly_one_wins<S: Store>(store: S) {
    let b = business(&store, 1).await;
    let tenant = b.fixture.tenant;
    for _ in 0..5 {
        let before = configuration(&store, tenant).await;
        let tasks: Vec<_> = (0..8_u32)
            .map(|n| {
                let store = store.clone();
                let service = Service {
                    price_minor: n,
                    ..haircut()
                };
                tokio::spawn(async move {
                    let add = Change::AddService(service);
                    store
                        .change_configuration(tenant, before.version, add)
                        .await
                })
            })
            .collect();
        let mut won = 0;
        for task in tasks {
            match task.await.expect("task") {
                Ok(changed) => {
                    assert_eq!(changed.version, before.version + 1);
                    won += 1;
                }
                Err(error) => assert_eq!(error, StorageError::StaleVersion),
            }
        }
        assert_eq!(won, 1);
        let after = configuration(&store, tenant).await;
        assert_eq!(after.version, before.version + 1);
        let services = after.business.services.len();
        assert_eq!(services, before.business.services.len() + 1);
    }
}

/// Ids of another business and ids of nobody get the same answer.
pub(super) async fn unknown_ids_are_refused_and_nothing_is_written<S: Store>(store: S) {
    let (b, other) = (business(&store, 1).await, business(&store, 1).await);
    let tenant = b.fixture.tenant;
    let holiday = day_off(None, DAY, DAY);
    let add = Change::AddDayOff {
        day_off: holiday.clone(),
        now: now(),
    };
    change(&store, other.fixture.tenant, add).await;
    let before = configuration(&store, tenant).await;
    let theirs = configuration(&store, other.fixture.tenant).await;

    let member = b.fixture.id(0);
    let with = |id: StaffId, service: ServiceId| professional(id, "Eva", &[service]);
    let nobody = ServiceId::new(Uuid::new_v4());
    let (missing, unknown) = (StorageError::NotFound, StorageError::UnknownService);
    let mut attempts = vec![
        (Change::ReplaceService(haircut()), &missing),
        (Change::ReplaceProfessional(stranger()), &missing),
        (
            Change::RemoveDayOff(DayOffId::new(nobody.as_uuid())),
            &missing,
        ),
        (
            Change::AddDayOff {
                day_off: day_off(Some(stranger().id), DAY, DAY),
                now: now(),
            },
            &missing,
        ),
    ];
    for service in [nobody, other.service.id] {
        attempts.push((Change::ReplaceProfessional(with(member, service)), &unknown));
        attempts.push((
            Change::AddProfessional(with(stranger().id, service)),
            &unknown,
        ));
    }
    for step in one_of_each(&other, holiday.id) {
        let expected = match step {
            Change::AddProfessional(_) => &unknown,
            _ => &missing,
        };
        attempts.push((step, expected));
    }
    for (step, expected) in attempts {
        let refused = store.change_configuration(tenant, before.version, step.clone());
        assert_eq!(refused.await.as_ref(), Err(expected), "{step:?}");
        if let Change::AddProfessional(added) = step {
            // Not even registered.
            let version = store.config_version(tenant, added.id).await;
            assert_eq!(version, Err(StorageError::NotFound));
        }
    }
    assert_eq!(configuration(&store, tenant).await, before);
    let after = configuration(&store, other.fixture.tenant).await;
    assert_eq!(after, theirs);
}

pub(super) async fn adding_what_exists_is_refused<S: Store>(store: S) {
    let b = business(&store, 1).await;
    let tenant = b.fixture.tenant;
    let before = configuration(&store, tenant).await;
    let member = professional(b.fixture.id(0), "Eva", &[]);
    for step in [
        Change::AddService(b.service.clone()),
        Change::AddProfessional(member),
    ] {
        let refused = store
            .change_configuration(tenant, before.version, step)
            .await;
        assert!(matches!(refused, Err(StorageError::InvalidRequest(_))));
    }
    assert_eq!(configuration(&store, tenant).await, before);
}

pub(super) async fn a_business_without_settings_has_no_configuration<S: Store>(store: S) {
    let bare = fixture(&store, 1).await;
    assert_eq!(store.load_configuration(bare.tenant).await, Ok(None));
    for tenant in [bare.tenant, TenantId::new(Uuid::new_v4())] {
        let add = Change::AddService(haircut());
        let refused = store.change_configuration(tenant, 0, add).await;
        assert_eq!(refused, Err(StorageError::NotFound));
    }

    // Registered by the operator but never configured: the panel does not
    // show it, so it cannot change it either.
    let b = business(&store, 0).await;
    let hidden = super::support::add_staff(&store, b.fixture.tenant).await;
    let loaded = configuration(&store, b.fixture.tenant).await;
    assert!(loaded.business.staff.is_empty());
    for step in [
        Change::ReplaceProfessional(professional(hidden.staff, "Eva", &[])),
        Change::AddDayOff {
            day_off: day_off(Some(hidden.staff), DAY, DAY),
            now: now(),
        },
    ] {
        let refused = store.change_configuration(b.fixture.tenant, loaded.version, step);
        assert_eq!(refused.await, Err(StorageError::NotFound));
    }
}

pub(super) async fn a_change_bumps_only_the_professionals_it_affects<S: Store>(store: S) {
    let b = business(&store, 3).await;
    let tenant = b.fixture.tenant;
    let versions = || async {
        let mut versions = Vec::new();
        for member in &b.fixture.staff {
            let version = store.config_version(tenant, member.staff).await;
            versions.push(version.expect("version"));
        }
        versions
    };
    // Professional 2 performs nothing.
    let idle = professional(b.fixture.id(2), "Luis", &[]);
    change(&store, tenant, Change::ReplaceProfessional(idle)).await;
    let (holiday, vacation) = (
        day_off(None, DAY, DAY),
        day_off(Some(b.fixture.id(1)), DAY, DAY),
    );
    let add = |day_off| Change::AddDayOff {
        day_off,
        now: now(),
    };
    let marta = professional(b.fixture.id(0), "Marta", &[b.service.id]);
    for (step, bumps) in [
        (Change::AddService(haircut()), [0, 0, 0]),
        (Change::ReplaceService(b.service.clone()), [1, 1, 0]),
        (Change::ReplaceProfessional(marta), [1, 0, 0]),
        (Change::AddProfessional(stranger()), [0, 0, 0]),
        (Change::ReplaceHours(weekly(8, 20)), [1, 1, 1]),
        (add(holiday.clone()), [1, 1, 1]),
        (add(vacation.clone()), [0, 1, 0]),
        (Change::RemoveDayOff(holiday.id), [1, 1, 1]),
        (Change::RemoveDayOff(vacation.id), [0, 1, 0]),
    ] {
        let before = versions().await;
        change(&store, tenant, step.clone()).await;
        let expected: Vec<_> = before.iter().zip(bumps).map(|(v, n)| v + n).collect();
        assert_eq!(versions().await, expected, "{step:?}");
    }
}

/// Seven intervals on Monday, one more than the panel accepts.
fn seven_intervals() -> WeeklySchedule {
    let mut schedule = WeeklySchedule::new();
    for hour in 8..15 {
        let interval = DailyInterval::new(time(hour, 0, 0, 0), time(hour, 30, 0, 0));
        let added = schedule.add_interval(Weekday::Monday, interval.expect("interval"));
        added.expect("added");
    }
    schedule
}

pub(super) async fn limits_are_checked_before_anything_is_written<S: Store>(store: S) {
    let b = business(&store, 1).await;
    let tenant = b.fixture.tenant;
    let before = configuration(&store, tenant).await;
    let mut busy = stranger();
    busy.shifts = seven_intervals();
    let long = Service {
        timing: service(721, 0),
        ..haircut()
    };
    for (step, error) in [
        (Change::AddService(long), LimitError::DurationTooLong),
        (Change::AddProfessional(busy), LimitError::TooManyIntervals),
    ] {
        let refused = store
            .change_configuration(tenant, before.version, step)
            .await;
        assert_eq!(refused, Err(StorageError::LimitExceeded(error)));
    }
    assert_eq!(configuration(&store, tenant).await, before);
}

/// The operator may store more, and so did older versions.
pub(super) async fn data_beyond_the_limits_loads_and_is_brought_within_them_by_an_edit<S: Store>(
    store: S,
) {
    let b = business(&store, 1).await;
    let tenant = b.fixture.tenant;
    let mut settings = b.settings.clone();
    settings.opening_hours = seven_intervals();
    let endless = Service {
        timing: service(24 * 60, 24 * 60),
        price_minor: u32::MAX,
        ..haircut()
    };
    let mut member = professional(b.fixture.id(0), "Marta", &[endless.id]);
    member.shifts = seven_intervals();
    let saved = store.save_settings(tenant, settings.clone()).await;
    saved.expect("settings");
    let saved = store.save_service(tenant, endless.clone()).await;
    saved.expect("service");
    let saved = store.save_professional(tenant, member.clone()).await;
    saved.expect("professional");

    let loaded = configuration(&store, tenant).await.business;
    assert_eq!(loaded.settings, settings);
    assert!(loaded.services.contains(&endless));
    assert_eq!(loaded.staff[0].professional, member);
    // A change elsewhere is not held back by them.
    change(&store, tenant, Change::AddService(haircut())).await;

    // An edit is, until it brings them within the limits.
    let version = configuration(&store, tenant).await.version;
    let mut within = (endless.clone(), member.clone());
    within.0.timing = service(720, 240);
    within.0.price_minor = 10_000_000;
    within.1.shifts = weekly(8, 20);
    for (as_it_is, error, accepted) in [
        (
            Change::ReplaceService(endless),
            LimitError::DurationTooLong,
            Change::ReplaceService(within.0.clone()),
        ),
        (
            Change::ReplaceProfessional(member),
            LimitError::TooManyIntervals,
            Change::ReplaceProfessional(within.1.clone()),
        ),
    ] {
        let version = configuration(&store, tenant).await.version;
        let refused = store.change_configuration(tenant, version, as_it_is).await;
        assert_eq!(refused, Err(StorageError::LimitExceeded(error)));
        change(&store, tenant, accepted).await;
    }
    let stored = configuration(&store, tenant).await;
    assert_eq!(stored.version, version + 2);
    assert!(stored.business.services.contains(&within.0));
    assert_eq!(stored.business.staff[0].professional, within.1);
}

pub(super) async fn a_full_business_takes_no_more<S: Store>(store: S) {
    let b = business(&store, 0).await;
    let tenant = b.fixture.tenant;
    let full = |collection| Err(StorageError::LimitExceeded(LimitError::Full(collection)));
    // One is there already.
    for _ in 2..Collection::Services.max() {
        let mut service = haircut();
        service.active = false;
        store.save_service(tenant, service).await.expect("save");
    }
    change(&store, tenant, Change::AddService(haircut())).await;
    let version = configuration(&store, tenant).await.version;
    let add = Change::AddService(haircut());
    let refused = store.change_configuration(tenant, version, add).await;
    assert_eq!(refused, full(Collection::Services));

    // One nobody configured does not count: the panel does not show it.
    super::support::add_staff(&store, tenant).await;
    for _ in 1..Collection::Professionals.max() {
        let mut member = stranger();
        member.active = false;
        store.create_staff(tenant, member.id).await.expect("create");
        store.save_professional(tenant, member).await.expect("save");
    }
    change(&store, tenant, Change::AddProfessional(stranger())).await;
    let version = configuration(&store, tenant).await.version;
    let add = Change::AddProfessional(stranger());
    let refused = store.change_configuration(tenant, version, add).await;
    assert_eq!(refused, full(Collection::Professionals));
    // Those that are there can still change.
    change(&store, tenant, Change::ReplaceService(b.service.clone())).await;
}
