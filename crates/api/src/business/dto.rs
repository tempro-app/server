//! The JSON of the public booking API. Field names are part of the contract
//! (`api/openapi.yaml`); requests reject fields they do not know.

use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};
use tempro_core::{
    BookedService, BookingDetails, Business, BusinessTimeZone, Customer, CustomerName, DayOpenings,
    EmailAddress, EntryStatus, PhoneNumber, ServiceId, StaffId, VerificationToken,
};
use uuid::Uuid;

use super::flow::{BookCommand, Booked, Period};
use crate::error::ApiError;

const DEFAULT_DAYS: u8 = 7;
const MAX_DAYS: u8 = 31;
/// The longest token Turnstile issues.
const MAX_TURNSTILE_TOKEN: usize = 2048;

/// `instant` in RFC 3339 with the offset the business has at that moment.
fn local(instant: Timestamp, zone: &TimeZone) -> String {
    instant
        .display_with_offset(zone.to_offset(instant))
        .to_string()
}

fn instant(text: &str) -> Result<Timestamp, ApiError> {
    text.parse().map_err(|_| ApiError::INVALID_REQUEST)
}

// ---------------------------------------------------------------- requests

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AvailabilityQuery {
    service_id: Uuid,
    staff_id: Option<Uuid>,
    from: String,
    days: Option<u8>,
}

impl AvailabilityQuery {
    pub(super) fn service_id(&self) -> ServiceId {
        ServiceId::new(self.service_id)
    }

    pub(super) fn staff_id(&self) -> Option<StaffId> {
        self.staff_id.map(StaffId::new)
    }

    pub(super) fn period(&self) -> Result<Period, ApiError> {
        let days = self.days.unwrap_or(DEFAULT_DAYS);
        // The parser also takes other ISO 8601 spellings; the contract does
        // not.
        if self.from.len() != "YYYY-MM-DD".len() || !(1..=MAX_DAYS).contains(&days) {
            return Err(ApiError::INVALID_REQUEST);
        }
        let first: Date = self.from.parse().map_err(|_| ApiError::INVALID_REQUEST)?;
        Ok(Period { first, days })
    }
}

/// No `Debug`: it holds personal data that is not validated yet.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BookBody {
    service_id: Uuid,
    staff_id: Option<Uuid>,
    start: String,
    customer: CustomerBody,
    turnstile_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CustomerBody {
    name: String,
    phone: String,
    email: Option<String>,
}

impl BookBody {
    pub(super) fn into_command(self) -> Result<BookCommand, ApiError> {
        let token = self.turnstile_token.unwrap_or_default();
        if token.chars().count() > MAX_TURNSTILE_TOKEN {
            return Err(ApiError::INVALID_REQUEST);
        }
        let token = Some(token).filter(|token| !token.trim().is_empty());
        Ok(BookCommand {
            verification: token.map(VerificationToken::new),
            service: ServiceId::new(self.service_id),
            staff: self.staff_id.map(StaffId::new),
            start: instant(&self.start)?,
            customer: Customer {
                name: CustomerName::new(&self.customer.name)?,
                phone: PhoneNumber::new(&self.customer.phone)?,
                email: self
                    .customer
                    .email
                    .as_deref()
                    .map(EmailAddress::new)
                    .transpose()?,
            },
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RescheduleBody {
    start: String,
}

impl RescheduleBody {
    pub(super) fn start(&self) -> Result<Timestamp, ApiError> {
        instant(&self.start)
    }
}

// --------------------------------------------------------------- responses

#[derive(Debug, Serialize)]
struct PriceDto {
    amount_minor: u32,
    currency: String,
}

#[derive(Debug, Serialize)]
struct ServiceDto {
    id: Uuid,
    name: String,
    duration_minutes: i64,
    price: PriceDto,
}

impl ServiceDto {
    fn new(service: &BookedService, duration_minutes: i64) -> Self {
        Self {
            id: service.id.as_uuid(),
            name: service.name.as_str().to_owned(),
            duration_minutes,
            price: PriceDto {
                amount_minor: service.price.amount_minor,
                currency: service.price.currency.as_str().to_owned(),
            },
        }
    }
}

#[derive(Debug, Serialize)]
struct StaffDto {
    id: Uuid,
    name: String,
    service_ids: Vec<Uuid>,
}

/// The public profile: only what is active, nothing private.
#[derive(Debug, Serialize)]
pub(crate) struct BusinessDto {
    slug: String,
    name: String,
    time_zone: String,
    currency: String,
    locale: String,
    services: Vec<ServiceDto>,
    staff: Vec<StaffDto>,
}

impl BusinessDto {
    pub(crate) fn new(business: &Business) -> Self {
        let settings = &business.settings;
        let services: Vec<ServiceDto> = business
            .active_services()
            .map(|service| {
                let minutes = service.timing.duration().as_mins();
                ServiceDto::new(&business.booked(service), minutes)
            })
            .collect();
        let staff = business
            .active_staff()
            .map(|member| StaffDto {
                id: member.professional.id.as_uuid(),
                name: member.professional.name.as_str().to_owned(),
                service_ids: services
                    .iter()
                    .map(|service| service.id)
                    .filter(|id| member.professional.services.contains(&ServiceId::new(*id)))
                    .collect(),
            })
            .collect();
        Self {
            slug: settings.slug.as_str().to_owned(),
            name: settings.name.as_str().to_owned(),
            time_zone: settings.time_zone.name().to_owned(),
            currency: settings.currency.as_str().to_owned(),
            locale: settings.locale.as_str().to_owned(),
            services,
            staff,
        }
    }
}

/// The open starts of one business date.
#[derive(Debug, Serialize)]
pub(crate) struct DayDto {
    date: String,
    starts: Vec<String>,
}

impl DayDto {
    pub(super) fn new(day: &DayOpenings<StaffId>, zone: &TimeZone) -> Self {
        Self {
            date: day.date.to_string(),
            starts: day.slots.iter().map(|s| local(s.start, zone)).collect(),
        }
    }
}

#[derive(Debug, Serialize)]
pub(super) struct AvailabilityDto {
    service_id: Uuid,
    staff_id: Option<Uuid>,
    time_zone: String,
    days: Vec<DayDto>,
}

impl AvailabilityDto {
    pub(super) fn new(
        query: &AvailabilityQuery,
        business: &Business,
        days: &[DayOpenings<StaffId>],
    ) -> Self {
        let time_zone = &business.settings.time_zone;
        Self {
            service_id: query.service_id,
            staff_id: query.staff_id,
            time_zone: time_zone.name().to_owned(),
            days: days
                .iter()
                .map(|day| DayDto::new(day, time_zone.zone()))
                .collect(),
        }
    }
}

#[derive(Serialize)]
struct CustomerDto {
    name: String,
    phone: String,
    email: Option<String>,
}

#[derive(Serialize)]
struct BookedStaffDto {
    id: Uuid,
    name: Option<String>,
}

/// A booking as its customer sees it. No `Debug`: it holds personal data.
#[derive(Serialize)]
pub(super) struct BookingDto {
    id: Uuid,
    status: &'static str,
    start: String,
    end: String,
    time_zone: String,
    service: ServiceDto,
    staff: BookedStaffDto,
    customer: CustomerDto,
    manage_token_expires_at: String,
}

impl BookingDto {
    pub(super) fn new(details: &BookingDetails, time_zone: &BusinessTimeZone) -> Self {
        let service = details.appointment.appointment.service_range();
        let (zone, customer) = (time_zone.zone(), &details.customer);
        Self {
            id: details.appointment.booking.as_uuid(),
            status: match details.appointment.status {
                EntryStatus::Active => "confirmed",
                EntryStatus::Cancelled => "cancelled",
            },
            start: local(service.start(), zone),
            end: local(service.end(), zone),
            time_zone: time_zone.name().to_owned(),
            service: ServiceDto::new(&details.service, service.duration().as_mins()),
            staff: BookedStaffDto {
                id: details.appointment.staff.as_uuid(),
                name: details.staff_name.as_ref().map(|n| n.as_str().to_owned()),
            },
            customer: CustomerDto {
                name: customer.name.as_str().to_owned(),
                phone: customer.phone.as_str().to_owned(),
                email: customer.email.as_ref().map(|e| e.as_str().to_owned()),
            },
            manage_token_expires_at: local(details.token_expiry(), zone),
        }
    }
}

/// The response to a new booking. No `Debug`: it holds the secret token.
#[derive(Serialize)]
pub(super) struct BookedDto {
    booking: BookingDto,
    /// `null` on an idempotent replay: only the hash is stored.
    manage_token: Option<String>,
}

impl BookedDto {
    pub(super) fn new(booked: &Booked) -> Self {
        Self {
            booking: BookingDto::new(&booked.details, &booked.time_zone),
            manage_token: booked.token.as_ref().map(tempro_core::ManageToken::reveal),
        }
    }
}
