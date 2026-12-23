use super::*;
use crate::appointment::Appointment;
use crate::booking::{BookedService, BookingSource, Price};
use crate::business::{Currency, DisplayName};
use crate::customer::{Customer, CustomerName, EmailAddress, PhoneNumber};
use crate::ids::{AppointmentId, ServiceId, StaffId};
use crate::ports::AppointmentView;
use crate::time_range::TimeRange;

const SECOND: SignedDuration = SignedDuration::from_secs(1);

fn start() -> Timestamp {
    "2030-03-04T10:00:00Z".parse().expect("timestamp")
}

fn booking() -> BookingDetails {
    let end = start() + SignedDuration::from_mins(30);
    let service = TimeRange::new(start(), end).expect("range");
    BookingDetails {
        appointment: AppointmentView {
            id: AppointmentId::new(Uuid::nil()),
            booking: BookingId::new(Uuid::nil()),
            staff: StaffId::new(Uuid::nil()),
            appointment: Appointment::new(service, end).expect("appointment"),
            status: EntryStatus::Active,
        },
        staff_name: None,
        service: BookedService {
            id: ServiceId::new(Uuid::nil()),
            name: DisplayName::new("Haircut").expect("name"),
            price: Price {
                amount_minor: 1,
                currency: Currency::new("EUR").expect("currency"),
            },
        },
        customer: Customer {
            name: CustomerName::new("Ana").expect("name"),
            phone: PhoneNumber::new("+34600111222").expect("phone"),
            email: Some(EmailAddress::new("ana@mail.example").expect("email")),
        },
        source: BookingSource::Online,
    }
}

fn cancelled() -> BookingDetails {
    let mut booking = booking();
    booking.appointment.status = EntryStatus::Cancelled;
    booking
}

const NEWS: [BookingEmail; 2] = [BookingEmail::Confirmation, BookingEmail::Rescheduled];

#[test]
fn names_are_stable() {
    let names = BookingEmail::ALL.map(BookingEmail::as_str);
    assert_eq!(
        names,
        ["confirmation", "reminder", "rescheduled", "cancelled"]
    );
    for email in BookingEmail::ALL {
        let kind = format!("booking.{}", email.as_str());
        assert_eq!(email.job_kind().as_str(), kind);
    }
}

#[test]
fn only_some_emails_have_a_link_or_a_calendar_file() {
    let links = BookingEmail::ALL.map(BookingEmail::has_manage_link);
    assert_eq!(links, [true, true, true, false]);
    let calendars = BookingEmail::ALL.map(BookingEmail::has_calendar);
    assert_eq!(calendars, [true, false, true, false]);
}

#[test]
fn nobody_is_written_to_without_an_address() {
    for email in BookingEmail::ALL {
        for mut booking in [booking(), cancelled()] {
            booking.customer.email = None;
            let checked = email.check(&booking, start() - SECOND);
            assert_eq!(checked, Err(EmailSkip::NoAddress), "{email:?}");
        }
    }
}

#[test]
fn news_is_sent_until_the_appointment_begins() {
    for email in NEWS {
        for early in [SECOND, REMINDER_LEAD * 30] {
            assert_eq!(email.check(&booking(), start() - early), Ok(()));
        }
        for late in [SignedDuration::ZERO, SECOND] {
            let checked = email.check(&booking(), start() + late);
            assert_eq!(checked, Err(EmailSkip::Started));
        }
        let checked = email.check(&cancelled(), start() - SECOND);
        assert_eq!(checked, Err(EmailSkip::Cancelled));
    }
}

#[test]
fn a_reminder_is_sent_during_the_last_day() {
    let reminder = BookingEmail::Reminder;
    let earliest = start() - REMINDER_LEAD - REMINDER_TOLERANCE;
    for now in [earliest, start() - REMINDER_LEAD, start() - SECOND] {
        assert_eq!(reminder.check(&booking(), now), Ok(()), "{now}");
    }
    let too_early = reminder.check(&booking(), earliest - SECOND);
    assert_eq!(too_early, Err(EmailSkip::TooEarly));
    let started = reminder.check(&booking(), start());
    assert_eq!(started, Err(EmailSkip::Started));
    let cancelled = reminder.check(&cancelled(), start() - SECOND);
    assert_eq!(cancelled, Err(EmailSkip::Cancelled));
    let overflow = reminder.check(&booking(), Timestamp::MIN);
    assert_eq!(overflow, Err(EmailSkip::TooEarly));
}

#[test]
fn a_cancellation_is_told_only_while_it_matters() {
    let email = BookingEmail::Cancelled;
    assert_eq!(email.check(&cancelled(), start() - SECOND), Ok(()));
    let late = email.check(&cancelled(), start());
    assert_eq!(late, Err(EmailSkip::Started));
    let active = email.check(&booking(), start() - SECOND);
    assert_eq!(active, Err(EmailSkip::NotCancelled));
}

fn jobs(change: BookingChange, now: Timestamp) -> Vec<(String, u128, Timestamp)> {
    let booking = BookingId::new(Uuid::from_u128(9));
    let ids = [Uuid::from_u128(1), Uuid::from_u128(2)];
    let jobs = change.email_jobs(booking, now, ids).expect("jobs");
    jobs.into_iter()
        .map(|job| {
            let payload = format!("{{\"booking_id\":\"{}\"}}", booking.as_uuid());
            assert_eq!(job.payload.as_json(), payload);
            assert_eq!(job.max_attempts.get(), 12);
            (job.kind.to_string(), job.id.as_uuid().as_u128(), job.run_at)
        })
        .collect()
}

#[test]
fn a_new_start_is_told_now_and_reminded_a_day_before() {
    let due = start() - REMINDER_LEAD;
    for (change, news) in [
        (BookingChange::Booked(start()), "booking.confirmation"),
        (BookingChange::Rescheduled(start()), "booking.rescheduled"),
    ] {
        let now = due - SECOND;
        let expected = [
            (news.to_owned(), 1, now),
            ("booking.reminder".to_owned(), 2, due),
        ];
        assert_eq!(jobs(change, now), expected);
        // Not in the future any more: the news says it all.
        for now in [due, due + SECOND] {
            assert_eq!(jobs(change, now), [(news.to_owned(), 1, now)]);
        }
    }
    let first = BookingChange::Booked(Timestamp::MIN);
    assert_eq!(jobs(first, Timestamp::MIN).len(), 1, "overflow");
}

#[test]
fn a_cancellation_is_told_now() {
    let expected = [("booking.cancelled".to_owned(), 1, start())];
    assert_eq!(jobs(BookingChange::Cancelled, start()), expected);
}
