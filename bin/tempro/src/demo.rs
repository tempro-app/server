//! Demo data for local development and evaluation (`tempro seed-demo`,
//! `TEMPRO_SEED_DEMO=true`): one business with two professionals and three
//! services, bookable at `/b/demo` and `/v1/businesses/demo`, and its owner.
//!
//! Fixed identifiers make seeding idempotent: running it again, after an
//! interrupted run or on a database seeded by an older version, only creates
//! what is missing and never overwrites what is there.

use anyhow::Context as _;
use jiff::SignedDuration;
use jiff::civil::{Time, Weekday, time};
use tempro_core::{
    BookingPolicy, BufferPolicy, Business, BusinessConfigStore, BusinessDirectory,
    BusinessSettings, BusinessTimeZone, Currency, CustomerPolicy, DEFAULT_MAX_ACTIVE_PER_PHONE,
    DailyInterval, DisplayName, EmailPreferences, Locale, MemberEmail, MemberStore, NewMember,
    Professional, ReminderLead, Role, Service, ServiceId, ServiceTiming, Slug, StaffId,
    StaffRegistry, StorageError, TenantId, UserId, WeeklySchedule,
};
use uuid::Uuid;

/// The demo business.
pub(crate) const DEMO_TENANT: TenantId =
    TenantId::new(Uuid::from_u128(0x0000_0000_0000_4000_8000_00de_0000_0001));

/// The public name of the demo business in URLs.
pub(crate) const DEMO_SLUG: &str = "demo";

/// Who can sign in to the panel of the demo business. Nobody gets mail there:
/// the code is read in the local mail server.
pub(crate) const DEMO_OWNER: &str = "owner@example.com";

const DEMO_MEMBER: UserId = UserId::new(Uuid::from_u128(0x0000_0000_0000_4000_8000_00de_0000_0301));

/// The professionals of the demo business.
pub(crate) const DEMO_STAFF: [StaffId; 2] = [
    StaffId::new(Uuid::from_u128(0x0000_0000_0000_4000_8000_00de_0000_0101)),
    StaffId::new(Uuid::from_u128(0x0000_0000_0000_4000_8000_00de_0000_0102)),
];

/// The services of the demo business.
pub(crate) const DEMO_SERVICES: [ServiceId; 3] = [
    ServiceId::new(Uuid::from_u128(0x0000_0000_0000_4000_8000_00de_0000_0201)),
    ServiceId::new(Uuid::from_u128(0x0000_0000_0000_4000_8000_00de_0000_0202)),
    ServiceId::new(Uuid::from_u128(0x0000_0000_0000_4000_8000_00de_0000_0203)),
];

/// What a seeding run changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Seeded {
    /// Whether the demo business was created by this run.
    pub(crate) tenant_created: bool,
    /// Professionals created by this run.
    pub(crate) staff_created: usize,
    /// Whether settings, services or profiles were missing and were added.
    pub(crate) configured: bool,
    /// Whether the owner was created by this run.
    pub(crate) owner_created: bool,
}

/// Creates whatever is missing of the demo business.
///
/// # Errors
/// Any storage failure, for example the demo slug taken by another business.
pub(crate) async fn seed<S>(store: &S) -> anyhow::Result<Seeded>
where
    S: StaffRegistry + BusinessDirectory + BusinessConfigStore + MemberStore,
{
    let mut seeded = Seeded {
        tenant_created: false,
        staff_created: 0,
        configured: false,
        owner_created: false,
    };
    for staff in DEMO_STAFF {
        match store.config_version(DEMO_TENANT, staff).await {
            Ok(_) => continue,
            Err(StorageError::NotFound) => {}
            Err(other) => return Err(other.into()),
        }
        match store.create_staff(DEMO_TENANT, staff).await {
            Ok(()) => {}
            // The business does not exist yet.
            Err(StorageError::NotFound) => {
                store.create_tenant(DEMO_TENANT).await?;
                seeded.tenant_created = true;
                store.create_staff(DEMO_TENANT, staff).await?;
            }
            Err(other) => return Err(other.into()),
        }
        seeded.staff_created += 1;
    }
    seeded.configured = configure(store).await?;
    seeded.owner_created = add_owner(store).await?;
    Ok(seeded)
}

/// Adds the owner, unless the business has one or the email is a member;
/// whether it did.
async fn add_owner<S: MemberStore>(store: &S) -> anyhow::Result<bool> {
    let owner = NewMember {
        tenant: DEMO_TENANT,
        member: DEMO_MEMBER,
        email: MemberEmail::new(DEMO_OWNER)?,
        role: Role::Owner,
        staff: None,
    };
    match store.add_member(owner).await {
        Ok(()) => Ok(true),
        Err(StorageError::OwnerExists | StorageError::AlreadyMember) => Ok(false),
        Err(other) => Err(other.into()),
    }
}

/// Adds the missing settings, services and profiles; whether there were any.
async fn configure<S>(store: &S) -> anyhow::Result<bool>
where
    S: BusinessDirectory + BusinessConfigStore,
{
    let mut changed = false;
    if store.load_business(DEMO_TENANT).await?.is_none() {
        store.save_settings(DEMO_TENANT, settings()?).await?;
        changed = true;
    }
    let stored: Business = store
        .load_business(DEMO_TENANT)
        .await?
        .context("the demo business has no settings")?;
    for service in services()? {
        if stored.services.iter().all(|s| s.id != service.id) {
            store.save_service(DEMO_TENANT, service).await?;
            changed = true;
        }
    }
    for member in professionals()? {
        // One without a name was created by an older version, or just now.
        if stored.staff.iter().all(|m| m.professional.id != member.id) {
            store.save_professional(DEMO_TENANT, member).await?;
            changed = true;
        }
    }
    Ok(changed)
}

const WEEKDAYS: [Weekday; 5] = [
    Weekday::Monday,
    Weekday::Tuesday,
    Weekday::Wednesday,
    Weekday::Thursday,
    Weekday::Friday,
];
const MORNING: (Time, Time) = (time(10, 0, 0, 0), time(14, 0, 0, 0));
const AFTERNOON: (Time, Time) = (time(16, 30, 0, 0), time(20, 30, 0, 0));

fn settings() -> anyhow::Result<BusinessSettings> {
    Ok(BusinessSettings {
        slug: Slug::new(DEMO_SLUG)?,
        name: DisplayName::new("Demo Barbershop")?,
        time_zone: BusinessTimeZone::new("Europe/Madrid")?,
        currency: Currency::new("EUR")?,
        locale: Locale::new("es-ES")?,
        opening_hours: hours(true)?,
        booking_policy: BookingPolicy::new(
            SignedDuration::from_mins(15),
            SignedDuration::from_mins(60),
            SignedDuration::from_hours(60 * 24),
            BufferPolicy::MayExceedClosing,
        )?,
        customer_policy: CustomerPolicy::new(
            SignedDuration::from_hours(2),
            DEFAULT_MAX_ACTIVE_PER_PHONE,
        )?,
        // All of them, to try them with a mail server.
        emails: EmailPreferences {
            confirmation: true,
            rescheduled: true,
            cancelled: true,
            reminder: Some(ReminderLead::new(24)?),
        },
    })
}

/// Monday to Friday, morning and afternoon, and maybe Saturday morning.
fn hours(saturday: bool) -> anyhow::Result<WeeklySchedule> {
    let mut hours = WeeklySchedule::new();
    let mut open = |day, (from, to)| -> anyhow::Result<()> {
        hours.add_interval(day, DailyInterval::new(from, to)?)?;
        Ok(())
    };
    for day in WEEKDAYS {
        open(day, MORNING)?;
        open(day, AFTERNOON)?;
    }
    if saturday {
        open(Weekday::Saturday, MORNING)?;
    }
    Ok(hours)
}

fn services() -> anyhow::Result<[Service; 3]> {
    let service = |index: usize, name, minutes, price_minor| -> anyhow::Result<Service> {
        Ok(Service {
            id: DEMO_SERVICES[index],
            name: DisplayName::new(name)?,
            timing: ServiceTiming::new(
                SignedDuration::from_mins(minutes),
                SignedDuration::from_mins(5),
            )?,
            price_minor,
            active: true,
        })
    };
    Ok([
        service(0, "Haircut", 30, 1_500)?,
        service(1, "Beard trim", 20, 1_000)?,
        service(2, "Haircut and beard", 45, 2_200)?,
    ])
}

fn professionals() -> anyhow::Result<[Professional; 2]> {
    Ok([
        Professional {
            id: DEMO_STAFF[0],
            name: DisplayName::new("Marta")?,
            active: true,
            services: DEMO_SERVICES.into_iter().collect(),
            shifts: hours(true)?,
        },
        // Fewer services and no Saturdays.
        Professional {
            id: DEMO_STAFF[1],
            name: DisplayName::new("Luis")?,
            active: true,
            services: DEMO_SERVICES[..2].iter().copied().collect(),
            shifts: hours(false)?,
        },
    ])
}

#[cfg(test)]
mod tests {
    use tempro_storage::SqliteStore;

    use crate::database::tests::TempSqlite;

    use tempro_core::ConfigurationStore as _;

    use super::*;
    use tempro_core::{BookingEmail, SettingsChange};

    async fn stored(store: &SqliteStore) -> Business {
        let business = store.load_business(DEMO_TENANT).await;
        business.expect("load").expect("configured")
    }

    #[tokio::test]
    async fn the_first_run_creates_the_business_and_its_staff() {
        let db = TempSqlite::new().await;
        let seeded = seed(&db.store).await.expect("seed");
        assert_eq!(
            seeded,
            Seeded {
                tenant_created: true,
                staff_created: DEMO_STAFF.len(),
                configured: true,
                owner_created: true,
            }
        );
        let business = stored(&db.store).await;
        assert_eq!(business.settings, settings().expect("settings"));
        let emails = business.settings.emails;
        assert!(BookingEmail::ALL.iter().all(|email| emails.allows(*email)));
        assert_eq!(emails.reminder.map(ReminderLead::hours), Some(24));
        let mut expected = services().expect("services");
        expected.sort_by(|a, b| a.name.as_str().cmp(b.name.as_str()));
        assert_eq!(business.services, expected);
        let staff: Vec<Professional> = business
            .staff
            .into_iter()
            .map(|member| member.professional)
            .collect();
        assert_eq!(staff, professionals().expect("staff"));
    }

    /// Otherwise the first change of any of them in the panel is refused.
    #[test]
    fn the_panel_accepts_the_settings_as_they_are() {
        let settings = settings().expect("settings");
        let unchanged = SettingsChange {
            name: settings.name,
            locale: settings.locale,
            booking_policy: settings.booking_policy,
            customer_policy: settings.customer_policy,
            emails: settings.emails,
        };
        assert_eq!(unchanged.check(), Ok(()));
    }

    #[tokio::test]
    async fn seeding_again_changes_nothing() {
        let db = TempSqlite::new().await;
        seed(&db.store).await.expect("first");
        let before = db.store.load_configuration(DEMO_TENANT).await;
        assert!(before.as_ref().is_ok_and(Option::is_some));
        let again = seed(&db.store).await.expect("second");
        assert_eq!(
            again,
            Seeded {
                tenant_created: false,
                staff_created: 0,
                configured: false,
                owner_created: false,
            }
        );
        // Every version is part of the comparison.
        assert_eq!(db.store.load_configuration(DEMO_TENANT).await, before);
    }

    #[tokio::test]
    async fn an_interrupted_run_is_completed() {
        let db = TempSqlite::new().await;
        // A previous run created the business and only the first professional.
        db.store.create_tenant(DEMO_TENANT).await.expect("tenant");
        db.store
            .create_staff(DEMO_TENANT, DEMO_STAFF[0])
            .await
            .expect("staff");

        let seeded = seed(&db.store).await.expect("seed");
        assert_eq!(
            seeded,
            Seeded {
                tenant_created: false,
                staff_created: 1,
                configured: true,
                owner_created: true,
            }
        );
        assert_eq!(stored(&db.store).await.staff.len(), DEMO_STAFF.len());
    }

    #[tokio::test]
    async fn a_database_seeded_by_an_older_version_is_completed() {
        let db = TempSqlite::new().await;
        // It only created identifiers.
        db.store.create_tenant(DEMO_TENANT).await.expect("tenant");
        for staff in DEMO_STAFF {
            let created = db.store.create_staff(DEMO_TENANT, staff).await;
            created.expect("staff");
        }
        let seeded = seed(&db.store).await.expect("seed");
        assert_eq!(
            seeded,
            Seeded {
                tenant_created: false,
                staff_created: 0,
                configured: true,
                owner_created: true,
            }
        );
        let business = stored(&db.store).await;
        assert_eq!(business.services.len(), DEMO_SERVICES.len());
        assert_eq!(business.active_staff().count(), DEMO_STAFF.len());
    }

    #[tokio::test]
    async fn seeding_keeps_what_was_edited_and_adds_what_is_missing() {
        let db = TempSqlite::new().await;
        db.store.create_tenant(DEMO_TENANT).await.expect("tenant");
        let mut edited = settings().expect("settings");
        edited.name = DisplayName::new("My shop").expect("name");
        let saved = db.store.save_settings(DEMO_TENANT, edited.clone()).await;
        saved.expect("settings");
        let mut retired = services().expect("services")[1].clone();
        retired.active = false;
        let saved = db.store.save_service(DEMO_TENANT, retired.clone()).await;
        saved.expect("service");

        assert!(seed(&db.store).await.expect("seed").configured);
        let business = stored(&db.store).await;
        assert_eq!(business.settings, edited);
        assert_eq!(business.services.len(), DEMO_SERVICES.len());
        assert!(business.services.contains(&retired));
    }

    #[tokio::test]
    async fn the_owner_can_sign_in_and_another_one_is_respected() {
        let db = TempSqlite::new().await;
        seed(&db.store).await.expect("seed");
        let owner = MemberEmail::new(DEMO_OWNER).expect("email");
        let found = db.store.memberships(owner.clone()).await.expect("members");
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].tenant, found[0].role), (DEMO_TENANT, Role::Owner));

        let other = sqlx::query("UPDATE members SET email = 'ana@mail.example'");
        other.execute(db.store.pool()).await.expect("update");
        assert!(!seed(&db.store).await.expect("again").owner_created);
        assert!(
            db.store
                .memberships(owner)
                .await
                .expect("members")
                .is_empty()
        );
    }

    #[tokio::test]
    async fn storage_failures_are_reported() {
        let db = TempSqlite::new().await;
        db.store.pool().close().await;
        let error = seed(&db.store).await.expect_err("closed");
        assert!(matches!(
            error.downcast_ref(),
            Some(StorageError::Backend(_))
        ));
    }
}
