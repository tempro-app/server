//! A booking to write about.

use jiff::{SignedDuration, Timestamp};
use tempro_core::{
    Appointment, AppointmentId, AppointmentView, BookedService, BookingDetails, BookingId,
    BookingLinks, BookingPolicy, BookingSource, BufferPolicy, BusinessSettings, BusinessTimeZone,
    Currency, Customer, CustomerName, CustomerPolicy, DisplayName, EmailAddress, EmailPreferences,
    EntryStatus, Locale, ManageToken, PhoneNumber, Price, ServiceId, Slug, StaffId, TimeRange,
    WeeklySchedule,
};
use uuid::Uuid;

pub(crate) fn start() -> Timestamp {
    "2030-03-04T09:00:00Z".parse().expect("timestamp")
}

pub(crate) fn booking() -> BookingDetails {
    let end = start() + SignedDuration::from_mins(30);
    let service = TimeRange::new(start(), end).expect("range");
    BookingDetails {
        appointment: AppointmentView {
            id: AppointmentId::new(Uuid::from_u128(1)),
            booking: BookingId::new(Uuid::from_u128(2)),
            staff: StaffId::new(Uuid::from_u128(3)),
            appointment: Appointment::new(service, end + SignedDuration::from_mins(10))
                .expect("appointment"),
            status: EntryStatus::Active,
        },
        staff_name: Some(name("Marta")),
        service: BookedService {
            id: ServiceId::new(Uuid::from_u128(4)),
            name: name("Corte de pelo"),
            price: Price {
                amount_minor: 1_850,
                currency: Currency::new("EUR").expect("currency"),
            },
        },
        customer: Customer {
            name: CustomerName::new("Ana Secreta").expect("name"),
            phone: PhoneNumber::new("+34600111222").expect("phone"),
            email: Some(EmailAddress::new("ana@mail.example").expect("email")),
        },
        source: BookingSource::Online,
    }
}

pub(crate) fn settings(locale: &str) -> BusinessSettings {
    let hour = SignedDuration::from_hours(1);
    BusinessSettings {
        slug: Slug::new("luna").expect("slug"),
        name: name("Peluquería Luna"),
        time_zone: BusinessTimeZone::new("Europe/Madrid").expect("zone"),
        currency: Currency::new("EUR").expect("currency"),
        locale: Locale::new(locale).expect("locale"),
        opening_hours: WeeklySchedule::new(),
        booking_policy: BookingPolicy::new(
            SignedDuration::from_mins(15),
            SignedDuration::ZERO,
            hour * 1000,
            BufferPolicy::MayExceedClosing,
        )
        .expect("policy"),
        customer_policy: CustomerPolicy::new(hour, 2).expect("policy"),
        emails: EmailPreferences::default(),
    }
}

/// Links as the server makes them.
pub(crate) struct Links;

impl BookingLinks for Links {
    fn booking_page(&self, slug: &Slug) -> String {
        format!("https://book.example/b/{}", slug.as_str())
    }

    fn manage_page(&self, slug: &Slug, token: &ManageToken) -> String {
        format!("{}/booking#{}", self.booking_page(slug), token.reveal())
    }
}

pub(crate) fn name(text: &str) -> DisplayName {
    DisplayName::new(text).expect("name")
}

/// Hostile names that a business can choose.
pub(crate) const HOSTILE: &str =
    "\"><script>alert(1)</script> Bcc: x@evil.example,; \\ {{ 7*7 }} & Peluquería";
