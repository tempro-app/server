//! A configured business: what the public API needs on top of [`Fixture`].

use std::collections::BTreeSet;

use jiff::Timestamp;
use jiff::civil::Date;
use tempro_core::{
    BookRequest, BookingRecord, BookingSource, Business, BusinessDirectory, BusinessSettings,
    BusinessTimeZone, CommandOutcome, Configuration, ConfigurationChange, ConfigurationSaved,
    Currency, Customer, CustomerName, CustomerPolicy, DayOff, DayOffId, DayRange, DisplayName,
    EmailAddress, EmailPreferences, Locale, ManageToken, PhoneNumber, Professional, ReminderLead,
    Service, ServiceId, Slug, StaffId, StorageError, TenantId,
};
use uuid::Uuid;

use super::{Fixture, Store, calendar, fixture, mins, service, weekly};

/// Two hours of notice, at most two active bookings per phone.
pub fn customer_policy() -> CustomerPolicy {
    CustomerPolicy::new(mins(120), 2).expect("policy")
}

pub fn customer(phone: &str) -> Customer {
    Customer {
        name: CustomerName::new("Ana María").expect("name"),
        phone: PhoneNumber::new(phone).expect("phone"),
        email: Some(EmailAddress::new("ana@mail.example").expect("email")),
    }
}

/// A token derived from `n`, for tests that need to know it.
pub fn token(n: u128) -> ManageToken {
    let mut bytes = [7; 32];
    bytes[..16].copy_from_slice(&n.to_be_bytes());
    ManageToken::from_random(bytes)
}

pub fn settings(slug: &str) -> BusinessSettings {
    BusinessSettings {
        slug: Slug::new(slug).expect("slug"),
        name: DisplayName::new("Test barber").expect("name"),
        time_zone: BusinessTimeZone::new("UTC").expect("zone"),
        currency: Currency::new("EUR").expect("currency"),
        locale: Locale::new("es-ES").expect("locale"),
        opening_hours: calendar().opening_hours,
        booking_policy: calendar().policy,
        customer_policy: customer_policy(),
        emails: all_emails(24),
    }
}

/// Every email, with a reminder `hours` before.
pub fn all_emails(hours: u8) -> EmailPreferences {
    EmailPreferences {
        confirmation: true,
        rescheduled: true,
        cancelled: true,
        reminder: Some(ReminderLead::new(hours).expect("lead")),
    }
}

pub fn haircut() -> Service {
    Service {
        id: ServiceId::new(Uuid::new_v4()),
        name: DisplayName::new("Haircut").expect("name"),
        timing: service(30, 0),
        price_minor: 1_500,
        active: true,
    }
}

/// A business with settings, one service and professionals who perform it.
#[derive(Debug, Clone)]
pub struct Configured {
    pub fixture: Fixture,
    pub settings: BusinessSettings,
    pub service: Service,
}

pub async fn business<S: Store>(store: &S, staff: usize) -> Configured {
    let mut f = fixture(store, staff).await;
    let settings = settings(&format!("t{}", Uuid::new_v4().simple()));
    let service = haircut();
    store
        .save_settings(f.tenant, settings.clone())
        .await
        .expect("settings");
    store
        .save_service(f.tenant, service.clone())
        .await
        .expect("service");
    for member in &f.staff {
        let professional = professional(member.staff, "Marta", &[service.id]);
        store
            .save_professional(f.tenant, professional)
            .await
            .expect("professional");
    }
    for member in &mut f.staff {
        member.config_version = store
            .config_version(f.tenant, member.staff)
            .await
            .expect("version");
    }
    Configured {
        fixture: f,
        settings,
        service,
    }
}

pub fn professional(id: tempro_core::StaffId, name: &str, services: &[ServiceId]) -> Professional {
    Professional {
        id,
        name: DisplayName::new(name).expect("name"),
        active: true,
        services: services.iter().copied().collect::<BTreeSet<_>>(),
        shifts: weekly(8, 20),
    }
}

/// A day off without a reason.
pub fn day_off(staff: Option<StaffId>, first: Date, last: Date) -> DayOff {
    DayOff {
        id: DayOffId::new(Uuid::new_v4()),
        staff,
        days: DayRange::new(first, last).expect("days"),
        reason: None,
    }
}

pub async fn configuration<S: Store>(store: &S, tenant: TenantId) -> Configuration {
    let loaded = store.load_configuration(tenant).await;
    loaded.expect("load").expect("configured")
}

/// Makes one change based on the version stored now.
pub async fn change<S: Store>(
    store: &S,
    tenant: TenantId,
    change: ConfigurationChange,
) -> ConfigurationSaved {
    let version = configuration(store, tenant).await.version;
    let changed = store.change_configuration(tenant, version, change);
    changed.await.expect("change")
}

impl Configured {
    /// Saves which emails the business sends.
    pub async fn choose<S: Store>(&self, store: &S, emails: EmailPreferences) {
        let settings = BusinessSettings {
            emails,
            ..self.settings.clone()
        };
        let saved = store.save_settings(self.fixture.tenant, settings).await;
        saved.expect("settings");
    }

    pub async fn load<S: BusinessDirectory>(&self, store: &S) -> Business {
        store
            .load_business(self.fixture.tenant)
            .await
            .expect("load")
            .expect("configured")
    }

    pub fn record(&self, phone: &str, token: &ManageToken) -> BookingRecord {
        BookingRecord {
            service: tempro_core::BookedService {
                id: self.service.id,
                name: self.service.name.clone(),
                price: tempro_core::Price {
                    amount_minor: self.service.price_minor,
                    currency: self.settings.currency.clone(),
                },
            },
            customer: customer(phone),
            source: BookingSource::Online,
            manage_token: token.hash(),
            policy: self.settings.customer_policy,
        }
    }

    /// A booking of `phone` with a token nobody needs to know.
    pub fn request(&self, phone: &str, start: Timestamp, who: &[usize]) -> BookRequest {
        BookRequest {
            record: Some(self.record(phone, &token(Uuid::new_v4().as_u128()))),
            ..self.fixture.book(start, who)
        }
    }

    pub async fn try_book<S: Store>(
        &self,
        store: &S,
        phone: &str,
        start: Timestamp,
        who: &[usize],
    ) -> Result<CommandOutcome, StorageError> {
        store.book(self.request(phone, start, who)).await
    }

    pub async fn book_for<S: Store>(
        &self,
        store: &S,
        phone: &str,
        start: Timestamp,
        who: &[usize],
    ) -> CommandOutcome {
        self.try_book(store, phone, start, who).await.expect("book")
    }
}
