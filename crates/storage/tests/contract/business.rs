//! The configuration of a business: round trip, versions and consistency.

use jiff::civil::{Weekday, time};
use tempro_core::{
    BookingPolicy, BufferPolicy, BusinessTimeZone, CustomerPolicy, DailyInterval, DisplayName,
    EmailPreferences, ReminderLead, Service, ServiceId, Slug, StaffId, StorageError, TenantId,
    WeeklySchedule,
};
use uuid::Uuid;

use super::support::business::{business, haircut, professional, settings};
use super::support::{Fixture, Store, add_staff, at, fixture, mins, service};

/// Split days, to cover several intervals per weekday.
fn split_week() -> WeeklySchedule {
    let mut schedule = WeeklySchedule::new();
    for (weekday, from, to) in [
        (Weekday::Monday, (9, 0), (14, 0)),
        (Weekday::Monday, (16, 30), (20, 15)),
        (Weekday::Sunday, (0, 0), (23, 59)),
    ] {
        let interval = DailyInterval::new(time(from.0, from.1, 0, 0), time(to.0, to.1, 0, 0));
        schedule
            .add_interval(weekday, interval.expect("interval"))
            .expect("added");
    }
    schedule
}

pub(super) async fn the_configuration_round_trips<S: Store>(store: S) {
    let configured = business(&store, 2).await;
    let f = &configured.fixture;
    let loaded = configured.load(&store).await;
    assert_eq!(loaded.tenant, f.tenant);
    assert_eq!(loaded.settings, configured.settings);
    assert_eq!(loaded.services, std::slice::from_ref(&configured.service));
    assert_eq!(loaded.staff.len(), 2);

    // Replace everything with other values.
    let mut changed = configured.settings.clone();
    changed.name = DisplayName::new("Otra peluquería").expect("name");
    changed.time_zone = BusinessTimeZone::new("Europe/Madrid").expect("zone");
    changed.opening_hours = split_week();
    changed.booking_policy = BookingPolicy::new(
        mins(20),
        mins(45),
        mins(60 * 24 * 30),
        BufferPolicy::WithinWorkingHours,
    )
    .expect("policy");
    changed.customer_policy = CustomerPolicy::new(mins(90), 5).expect("policy");
    changed.emails = EmailPreferences::default();
    store
        .save_settings(f.tenant, changed.clone())
        .await
        .expect("settings");
    let updated = Service {
        name: DisplayName::new("Corte").expect("name"),
        timing: service(45, 10),
        price_minor: u32::MAX,
        active: false,
        ..configured.service.clone()
    };
    store
        .save_service(f.tenant, updated.clone())
        .await
        .expect("service");
    let mut member = professional(f.id(0), "Marta", &[]);
    member.active = false;
    member.shifts = split_week();
    store
        .save_professional(f.tenant, member.clone())
        .await
        .expect("professional");

    let loaded = configured.load(&store).await;
    assert_eq!(loaded.settings, changed);
    assert_eq!(loaded.services, [updated]);
    let stored = loaded
        .staff
        .iter()
        .find(|m| m.professional.id == f.id(0))
        .expect("member");
    assert_eq!(stored.professional, member);

    let slug = &configured.settings.slug;
    assert_eq!(store.find_tenant(slug).await, Ok(Some(f.tenant)));
    let unknown = Slug::new("nobody-here").expect("slug");
    assert_eq!(store.find_tenant(&unknown).await, Ok(None));
}

pub(super) async fn unconfigured_tenants_and_staff_are_not_public<S: Store>(store: S) {
    // What the previous version of the server left behind.
    let old = fixture(&store, 1).await;
    assert_eq!(store.load_business(old.tenant).await, Ok(None));

    let configured = business(&store, 1).await;
    add_staff(&store, configured.fixture.tenant).await;
    assert_eq!(configured.load(&store).await.staff.len(), 1);
}

async fn versions<S: Store>(store: &S, f: &Fixture) -> Vec<u64> {
    let mut versions = Vec::new();
    for member in &f.staff {
        let version = store.config_version(f.tenant, member.staff).await;
        versions.push(version.expect("version"));
    }
    versions
}

pub(super) async fn every_write_bumps_the_affected_professionals<S: Store>(store: S) {
    let configured = business(&store, 3).await;
    let f = &configured.fixture;
    let other = haircut();
    store
        .save_service(f.tenant, other.clone())
        .await
        .expect("service");
    // Only professional 0 performs the other service.
    store
        .save_professional(f.tenant, professional(f.id(0), "Marta", &[other.id]))
        .await
        .expect("professional");
    let base = versions(&store, f).await;
    let plus = |bumps: [u64; 3]| {
        base.iter()
            .zip(bumps)
            .map(|(version, bump)| version + bump)
            .collect::<Vec<_>>()
    };

    store.save_service(f.tenant, other).await.expect("service");
    assert_eq!(versions(&store, f).await, plus([1, 0, 0]));
    store
        .save_professional(f.tenant, professional(f.id(1), "Luis", &[]))
        .await
        .expect("professional");
    assert_eq!(versions(&store, f).await, plus([1, 1, 0]));
    store
        .save_settings(f.tenant, configured.settings.clone())
        .await
        .expect("settings");
    assert_eq!(versions(&store, f).await, plus([2, 2, 1]));
    // The snapshot carries the same versions.
    let loaded = configured.load(&store).await;
    for (member, version) in f.staff.iter().zip(versions(&store, f).await) {
        let stored = loaded
            .staff
            .iter()
            .find(|m| m.professional.id == member.staff);
        assert_eq!(stored.expect("member").config_version, version);
    }
}

pub(super) async fn a_failed_write_changes_nothing<S: Store>(store: S) {
    let configured = business(&store, 1).await;
    let f = &configured.fixture;
    let before = configured.load(&store).await;

    let unknown_service = ServiceId::new(Uuid::new_v4());
    let result = store
        .save_professional(f.tenant, professional(f.id(0), "Eva", &[unknown_service]))
        .await;
    assert_eq!(result, Err(StorageError::NotFound), "unknown service");
    let stranger = professional(StaffId::new(Uuid::new_v4()), "Eva", &[]);
    let result = store.save_professional(f.tenant, stranger).await;
    assert_eq!(result, Err(StorageError::NotFound), "unknown professional");
    assert_eq!(configured.load(&store).await, before);

    let nobody = TenantId::new(Uuid::new_v4());
    let result = store.save_settings(nobody, settings("no-tenant")).await;
    assert_eq!(result, Err(StorageError::NotFound), "unknown tenant");
    let result = store.save_service(nobody, haircut()).await;
    assert_eq!(result, Err(StorageError::NotFound), "unknown tenant");
}

pub(super) async fn a_slug_has_one_owner_and_never_changes<S: Store>(store: S) {
    let (a, b) = (business(&store, 0).await, fixture(&store, 0).await);
    let slug = a.settings.slug.as_str();
    let result = store.save_settings(b.tenant, settings(slug)).await;
    assert_eq!(result, Err(StorageError::SlugTaken), "of another business");
    assert_eq!(store.load_business(b.tenant).await, Ok(None));
    let result = store
        .save_settings(a.fixture.tenant, settings("another-slug"))
        .await;
    assert_eq!(result, Err(StorageError::SlugTaken), "a second slug");
    assert_eq!(
        store.find_tenant(&a.settings.slug).await,
        Ok(Some(a.fixture.tenant))
    );
}

pub(super) async fn a_configuration_change_makes_a_booking_stale<S: Store>(store: S) {
    let configured = business(&store, 1).await;
    let request = configured.request("+34600111222", at(9, 0), &[0]);
    store
        .save_service(configured.fixture.tenant, configured.service.clone())
        .await
        .expect("service");
    assert!(matches!(
        store.book(request).await,
        Err(StorageError::StaleConfiguration { .. })
    ));
    assert_eq!(store.count_bookings(configured.fixture.tenant).await, 0);
}

/// Each write sets the phone limit to `n` and bumps the version: a snapshot
/// mixing two writes would break the constant difference between them.
pub(super) async fn the_configuration_is_read_at_one_instant<S: Store>(store: S) {
    const WRITES: u32 = 60;
    let configured = business(&store, 1).await;
    let tenant = configured.fixture.tenant;
    let base = configured.load(&store).await.staff[0].config_version;
    let writer = {
        let (store, configured) = (store.clone(), configured.clone());
        tokio::spawn(async move {
            for n in 1..=WRITES {
                let mut settings = configured.settings.clone();
                settings.customer_policy = CustomerPolicy::new(mins(0), n).expect("policy");
                store.save_settings(tenant, settings).await.expect("save");
            }
        })
    };
    let mut reads = 0;
    loop {
        let finished = writer.is_finished();
        let loaded = configured.load(&store).await;
        let version = loaded.staff[0].config_version;
        if version > base {
            let limit = loaded.settings.customer_policy.max_active_per_phone();
            assert_eq!(version - base, u64::from(limit), "after {reads} reads");
        }
        reads += 1;
        if finished {
            assert_eq!(version - base, u64::from(WRITES));
            break;
        }
    }
    writer.await.expect("writer");
}

pub(super) async fn agendas_are_loaded_in_the_order_asked<S: Store>(store: S) {
    let configured = business(&store, 2).await;
    let f = &configured.fixture;
    configured
        .book_for(&store, "+34600111222", at(9, 0), &[1])
        .await;
    let load = |staff: Vec<StaffId>| store.load_agendas(f.tenant, staff, Fixture::window());
    let counts = |agendas: Vec<tempro_core::LoadedAgenda>| {
        let counts = agendas.iter().map(|a| a.appointments.len());
        counts.collect::<Vec<_>>()
    };
    let agendas = load(vec![f.id(1), f.id(0)]).await.expect("agendas");
    assert_eq!(counts(agendas), [1, 0]);
    let agendas = load(vec![f.id(0), f.id(1)]).await.expect("agendas");
    assert_eq!(counts(agendas), [0, 1]);
}

/// Each choice has a place of its own.
pub(super) async fn the_chosen_emails_round_trip<S: Store>(store: S) {
    let b = business(&store, 1).await;
    let off = EmailPreferences::default();
    let lead = |hours| ReminderLead::new(hours).ok();
    for emails in [
        EmailPreferences {
            confirmation: true,
            ..off
        },
        EmailPreferences {
            rescheduled: true,
            ..off
        },
        EmailPreferences {
            cancelled: true,
            ..off
        },
        EmailPreferences {
            reminder: lead(1),
            ..off
        },
        EmailPreferences {
            reminder: lead(168),
            ..off
        },
        off,
    ] {
        b.choose(&store, emails).await;
        assert_eq!(b.load(&store).await.settings.emails, emails);
    }
}
