//! The configuration of a business: public profile, services, professionals
//! and policies, as one consistent snapshot.

use std::collections::BTreeSet;

use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;

use crate::availability::{BookingPolicy, BusinessCalendar, ServiceTiming};
use crate::booking::{BookedService, CustomerPolicy, Price};
use crate::days_off::DayRange;
use crate::email_preferences::EmailPreferences;
use crate::ids::{ServiceId, StaffId, TenantId};
use crate::ports::StaffConfig;
use crate::schedule::WeeklySchedule;
use crate::text::clean;

/// Why a business setting was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BusinessError {
    /// Not a slug.
    #[error("a slug has 3 to 63 lower-case letters, digits and single inner hyphens")]
    InvalidSlug,
    /// Empty, too long or with control characters.
    #[error(
        "a name must have 1 to {} characters and no control characters",
        DisplayName::MAX_CHARS
    )]
    InvalidName,
    /// Not in the IANA time zone database.
    #[error("unknown IANA time zone")]
    InvalidTimeZone,
    /// Not three upper-case letters.
    #[error("a currency is an ISO 4217 code of three upper-case letters")]
    InvalidCurrency,
    /// Not shaped like a language tag.
    #[error("a locale is a BCP 47 language tag of at most 35 characters")]
    InvalidLocale,
}

/// The public name of a business in URLs, unique in the installation.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Slug(String);

impl Slug {
    /// Validates a slug: 3 to 63 lower-case ASCII letters, digits and
    /// hyphens, with no hyphen at either end and no two in a row.
    ///
    /// # Errors
    /// [`BusinessError::InvalidSlug`].
    pub fn new(raw: &str) -> Result<Self, BusinessError> {
        let words_are_valid = raw.split('-').all(|word| {
            !word.is_empty()
                && word
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        });
        if !(3..=63).contains(&raw.len()) || !words_are_valid {
            return Err(BusinessError::InvalidSlug);
        }
        Ok(Self(raw.to_owned()))
    }

    /// The slug.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A public name (business, service, professional): trimmed, 1 to 100
/// characters, no control characters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayName(String);

impl DisplayName {
    /// The longest accepted name, in characters.
    pub const MAX_CHARS: usize = 100;

    /// Validates a name.
    ///
    /// # Errors
    /// [`BusinessError::InvalidName`].
    pub fn new(raw: &str) -> Result<Self, BusinessError> {
        clean(raw, Self::MAX_CHARS)
            .map(Self)
            .ok_or(BusinessError::InvalidName)
    }

    /// The name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// An ISO 4217 currency code (shape only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Currency(String);

impl Currency {
    /// Validates a code such as `EUR`.
    ///
    /// # Errors
    /// [`BusinessError::InvalidCurrency`].
    pub fn new(raw: &str) -> Result<Self, BusinessError> {
        if raw.len() != 3 || !raw.bytes().all(|b| b.is_ascii_uppercase()) {
            return Err(BusinessError::InvalidCurrency);
        }
        Ok(Self(raw.to_owned()))
    }

    /// The code.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A BCP 47 language tag such as `es-ES` (shape only).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Locale(String);

impl Locale {
    /// Validates a tag: a language of 2 or 3 letters, then subtags of 1 to 8
    /// letters or digits, at most 35 characters in total.
    ///
    /// # Errors
    /// [`BusinessError::InvalidLocale`].
    pub fn new(raw: &str) -> Result<Self, BusinessError> {
        let (language, rest) = raw
            .split_once('-')
            .map_or((raw, None), |(language, rest)| (language, Some(rest)));
        let language_is_valid =
            (2..=3).contains(&language.len()) && language.bytes().all(|b| b.is_ascii_alphabetic());
        let subtags_are_valid = rest.into_iter().flat_map(|r| r.split('-')).all(|subtag| {
            (1..=8).contains(&subtag.len()) && subtag.bytes().all(|b| b.is_ascii_alphanumeric())
        });
        if raw.len() > 35 || !language_is_valid || !subtags_are_valid {
            return Err(BusinessError::InvalidLocale);
        }
        Ok(Self(raw.to_owned()))
    }

    /// The tag.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A named IANA time zone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BusinessTimeZone {
    name: String,
    zone: TimeZone,
}

impl BusinessTimeZone {
    /// Looks up a zone such as `Europe/Madrid` in the time zone database.
    ///
    /// # Errors
    /// [`BusinessError::InvalidTimeZone`].
    pub fn new(name: &str) -> Result<Self, BusinessError> {
        let zone = TimeZone::get(name).map_err(|_| BusinessError::InvalidTimeZone)?;
        let name = zone
            .iana_name()
            .ok_or(BusinessError::InvalidTimeZone)?
            .to_owned();
        Ok(Self { name, zone })
    }

    /// The IANA name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The rules of the zone.
    #[must_use]
    pub const fn zone(&self) -> &TimeZone {
        &self.zone
    }

    /// The date there at `instant`.
    #[must_use]
    pub fn date_of(&self, instant: Timestamp) -> Date {
        self.zone.to_datetime(instant).date()
    }
}

/// The settings of a business, shared by its services and professionals.
#[derive(Debug, Clone, PartialEq)]
pub struct BusinessSettings {
    /// The name in public URLs.
    pub slug: Slug,
    /// The public name.
    pub name: DisplayName,
    /// The zone every schedule is interpreted in.
    pub time_zone: BusinessTimeZone,
    /// The currency of every price.
    pub currency: Currency,
    /// The language to talk to customers in.
    pub locale: Locale,
    /// When the business is open.
    pub opening_hours: WeeklySchedule,
    /// Grid, buffer policy and booking window.
    pub booking_policy: BookingPolicy,
    /// What customers may do on their own.
    pub customer_policy: CustomerPolicy,
    /// Which emails customers get, if the server can send them.
    pub emails: EmailPreferences,
}

/// A service a customer can book.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    /// The service.
    pub id: ServiceId,
    /// The public name.
    pub name: DisplayName,
    /// Duration and buffer.
    pub timing: ServiceTiming,
    /// The price in minor units (cents) of the business currency.
    pub price_minor: u32,
    /// Whether it can be booked. Services are never deleted.
    pub active: bool,
}

/// A member of the staff who takes appointments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Professional {
    /// The professional.
    pub id: StaffId,
    /// The public name.
    pub name: DisplayName,
    /// Whether they take new appointments.
    pub active: bool,
    /// The services they perform.
    pub services: BTreeSet<ServiceId>,
    /// When they work, in the business time zone.
    pub shifts: WeeklySchedule,
}

/// A professional as stored, with the version of their configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaffMember {
    /// The professional.
    pub professional: Professional,
    /// The version read together with the rest of the snapshot.
    pub config_version: u64,
    /// The days the professional does not work, whatever the shifts.
    pub days_off: Vec<DayRange>,
}

impl StaffMember {
    /// What a booking command needs to re-validate this professional.
    #[must_use]
    pub fn config(&self) -> StaffConfig {
        StaffConfig {
            staff: self.professional.id,
            schedule: self.professional.shifts.clone(),
            config_version: self.config_version,
            days_off: self.days_off.clone(),
        }
    }
}

/// Everything about a business a booking depends on, read at one instant.
#[derive(Debug, Clone, PartialEq)]
pub struct Business {
    /// The tenant.
    pub tenant: TenantId,
    /// Profile, opening hours and policies.
    pub settings: BusinessSettings,
    /// Every service, inactive ones included.
    pub services: Vec<Service>,
    /// Every professional with a public name, inactive ones included.
    pub staff: Vec<StaffMember>,
    /// The days the whole business is closed, whatever the opening hours.
    pub closed_days: Vec<DayRange>,
}

impl Business {
    /// The input of the availability engine.
    #[must_use]
    pub fn calendar(&self) -> BusinessCalendar {
        BusinessCalendar {
            time_zone: self.settings.time_zone.zone().clone(),
            opening_hours: self.settings.opening_hours.clone(),
            policy: self.settings.booking_policy,
            closed_days: self.closed_days.clone(),
        }
    }

    /// The services customers can see.
    pub fn active_services(&self) -> impl Iterator<Item = &Service> {
        self.services.iter().filter(|service| service.active)
    }

    /// The professionals customers can see.
    pub fn active_staff(&self) -> impl Iterator<Item = &StaffMember> {
        self.staff.iter().filter(|m| m.professional.active)
    }

    /// The active professionals who perform `service`: all of them, or only
    /// `staff` when the customer chose one.
    #[must_use]
    pub fn performers(&self, service: ServiceId, staff: Option<StaffId>) -> Vec<&StaffMember> {
        self.active_staff()
            .filter(|m| m.professional.services.contains(&service))
            .filter(|m| staff.is_none_or(|id| m.professional.id == id))
            .collect()
    }

    /// The snapshot of `service` a booking keeps.
    #[must_use]
    pub fn booked(&self, service: &Service) -> BookedService {
        BookedService {
            id: service.id,
            name: service.name.clone(),
            price: Price {
                amount_minor: service.price_minor,
                currency: self.settings.currency.clone(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use jiff::SignedDuration;
    use uuid::Uuid;

    use super::*;
    use crate::availability::BufferPolicy;

    fn mins(m: i64) -> SignedDuration {
        SignedDuration::from_mins(m)
    }

    /// One day of 2030.
    fn day(month: i8) -> DayRange {
        let day = jiff::civil::date(2030, month, 1);
        DayRange::new(day, day).expect("day")
    }

    fn service(n: u128, active: bool) -> Service {
        Service {
            id: ServiceId::new(Uuid::from_u128(n)),
            name: DisplayName::new("Haircut").expect("name"),
            timing: ServiceTiming::new(mins(30), mins(10)).expect("timing"),
            price_minor: 1_500,
            active,
        }
    }

    fn member(n: u128, active: bool, services: &[u128]) -> StaffMember {
        StaffMember {
            professional: Professional {
                id: StaffId::new(Uuid::from_u128(n)),
                name: DisplayName::new("Marta").expect("name"),
                active,
                services: services
                    .iter()
                    .map(|&s| ServiceId::new(Uuid::from_u128(s)))
                    .collect(),
                shifts: WeeklySchedule::new(),
            },
            config_version: 7,
            days_off: vec![day(2)],
        }
    }

    fn business() -> Business {
        Business {
            tenant: TenantId::new(Uuid::from_u128(1)),
            settings: BusinessSettings {
                slug: Slug::new("demo").expect("slug"),
                name: DisplayName::new("Demo").expect("name"),
                time_zone: BusinessTimeZone::new("Europe/Madrid").expect("zone"),
                currency: Currency::new("EUR").expect("currency"),
                locale: Locale::new("es-ES").expect("locale"),
                opening_hours: WeeklySchedule::new(),
                booking_policy: BookingPolicy::new(
                    mins(15),
                    mins(0),
                    mins(60),
                    BufferPolicy::MayExceedClosing,
                )
                .expect("policy"),
                customer_policy: CustomerPolicy::new(mins(0), 2).expect("policy"),
                emails: EmailPreferences::default(),
            },
            services: vec![service(10, true), service(11, false)],
            staff: vec![
                member(20, true, &[10]),
                member(21, false, &[10]),
                member(22, true, &[11]),
                member(23, true, &[10, 11]),
            ],
            closed_days: vec![day(1)],
        }
    }

    fn ids(members: &[&StaffMember]) -> Vec<u128> {
        members
            .iter()
            .map(|m| m.professional.id.as_uuid().as_u128())
            .collect()
    }

    #[test]
    fn slugs_are_strict() {
        for raw in ["abc", "a-1", "demo-barber-2", &"a".repeat(63)] {
            assert_eq!(Slug::new(raw).expect(raw).as_str(), raw);
        }
        for raw in [
            "",
            "ab",
            "Demo",
            "-abc",
            "abc-",
            "a--b",
            "a_b",
            "a b",
            "ñam",
            "a/b",
            &"a".repeat(64),
        ] {
            assert_eq!(Slug::new(raw), Err(BusinessError::InvalidSlug), "{raw}");
        }
    }

    #[test]
    fn display_names_are_trimmed_and_bounded() {
        assert_eq!(DisplayName::new(" Demo ").expect("valid").as_str(), "Demo");
        assert!(DisplayName::new(&"a".repeat(100)).is_ok());
        for raw in ["", "a\0", &"a".repeat(101)] {
            assert_eq!(DisplayName::new(raw), Err(BusinessError::InvalidName));
        }
    }

    #[test]
    fn currencies_are_three_upper_case_letters() {
        assert_eq!(Currency::new("EUR").expect("valid").as_str(), "EUR");
        for raw in ["", "EU", "EURO", "eur", "E1R"] {
            assert_eq!(Currency::new(raw), Err(BusinessError::InvalidCurrency));
        }
    }

    #[test]
    fn locales_look_like_language_tags() {
        let longest = "zh-aaaaaaaa-aaaaaaaa-aaaaaaaa-aaaaa";
        assert_eq!(longest.len(), 35);
        for raw in ["es", "es-ES", "zh-Hant-TW", "ast", "en-1", longest] {
            assert_eq!(Locale::new(raw).expect(raw).as_str(), raw);
        }
        for raw in [
            "",
            "e",
            "engl",
            "e1",
            "es-",
            "es_ES",
            "es-abcdefghi",
            "es-é",
            &format!("{longest}a"),
        ] {
            assert_eq!(Locale::new(raw), Err(BusinessError::InvalidLocale), "{raw}");
        }
    }

    #[test]
    fn time_zones_come_from_the_iana_database() {
        let zone = BusinessTimeZone::new("Europe/Madrid").expect("zone");
        assert_eq!(zone.name(), "Europe/Madrid");
        assert_eq!(zone.zone().iana_name(), Some("Europe/Madrid"));
        assert_eq!(BusinessTimeZone::new("UTC").expect("zone").name(), "UTC");
        for raw in ["", "Mars/Olympus", "+01:00"] {
            assert_eq!(
                BusinessTimeZone::new(raw),
                Err(BusinessError::InvalidTimeZone),
                "{raw}"
            );
        }
    }

    #[test]
    fn customers_only_see_what_is_active() {
        let business = business();
        let services: Vec<_> = business.active_services().map(|s| s.id).collect();
        assert_eq!(services, [ServiceId::new(Uuid::from_u128(10))]);
        assert_eq!(
            ids(&business.active_staff().collect::<Vec<_>>()),
            [20, 22, 23]
        );
    }

    #[test]
    fn performers_are_active_and_offer_the_service() {
        let business = business();
        let service = ServiceId::new(Uuid::from_u128(10));
        let staff = |n| Some(StaffId::new(Uuid::from_u128(n)));
        assert_eq!(ids(&business.performers(service, None)), [20, 23]);
        assert_eq!(ids(&business.performers(service, staff(23))), [23]);
        for other in [21, 22, 99] {
            assert!(business.performers(service, staff(other)).is_empty());
        }
    }

    #[test]
    fn the_snapshot_feeds_the_engine_and_the_commands() {
        let business = business();
        let calendar = business.calendar();
        assert_eq!(&calendar.time_zone, business.settings.time_zone.zone());
        assert_eq!(calendar.opening_hours, business.settings.opening_hours);
        assert_eq!(calendar.policy, business.settings.booking_policy);
        assert_eq!(calendar.closed_days, [day(1)]);

        let config = business.staff[0].config();
        assert_eq!(config.staff, business.staff[0].professional.id);
        assert_eq!(config.schedule, business.staff[0].professional.shifts);
        assert_eq!(config.config_version, 7);
        assert_eq!(config.days_off, [day(2)]);

        let booked = business.booked(&business.services[0]);
        assert_eq!(booked.id, business.services[0].id);
        assert_eq!(booked.name, business.services[0].name);
        assert_eq!(booked.price.amount_minor, 1_500);
        assert_eq!(booked.price.currency.as_str(), "EUR");
    }
}
