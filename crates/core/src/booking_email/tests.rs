use super::*;
use crate::appointment::Appointment;
use crate::booking::{BookedService, BookingSource, Price};
use crate::business::{Currency, DisplayName};
use crate::customer::{Customer, CustomerName, EmailAddress, PhoneNumber};
use crate::ids::{AppointmentId, ServiceId, StaffId};
use crate::ports::AppointmentView;
use crate::time_range::TimeRange;

fn lead(hours: u8) -> ReminderLead {
    ReminderLead::new(hours).expect("in range")
}

fn all(hours: u8) -> EmailPreferences {
    EmailPreferences {
        confirmation: true,
        rescheduled: true,
        cancelled: true,
        reminder: Some(lead(hours)),
    }
}

/// [`all`] but one.
fn without(email: BookingEmail) -> EmailPreferences {
    let mut chosen = all(24);
    match email {
        BookingEmail::Confirmation => chosen.confirmation = false,
        BookingEmail::Reminder => chosen.reminder = None,
        BookingEmail::Rescheduled => chosen.rescheduled = false,
        BookingEmail::Cancelled => chosen.cancelled = false,
    }
    chosen
}

const DAY: SignedDuration = SignedDuration::from_hours(24);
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
    let limited = BookingEmail::ALL.map(BookingEmail::is_limited);
    assert_eq!(limited, [true, false, true, true]);
}

#[test]
fn nobody_is_written_to_without_an_address() {
    for email in BookingEmail::ALL {
        for mut booking in [booking(), cancelled()] {
            booking.customer.email = None;
            let checked = email.check(&booking, &all(24), start() - SECOND);
            assert_eq!(checked, Err(EmailSkip::NoAddress), "{email:?}");
        }
    }
}

#[test]
fn news_is_sent_until_the_appointment_begins() {
    for email in NEWS {
        for early in [SECOND, DAY * 30] {
            assert_eq!(email.check(&booking(), &all(24), start() - early), Ok(()));
        }
        for late in [SignedDuration::ZERO, SECOND] {
            let checked = email.check(&booking(), &all(24), start() + late);
            assert_eq!(checked, Err(EmailSkip::Started));
        }
        let checked = email.check(&cancelled(), &all(24), start() - SECOND);
        assert_eq!(checked, Err(EmailSkip::Cancelled));
    }
}

#[test]
fn a_reminder_is_sent_from_its_lead_until_too_little_is_left() {
    let reminder = BookingEmail::Reminder;
    for hours in [1, 2, 4, 5, 24, 168] {
        let chosen = all(hours);
        let check = |now| reminder.check(&booking(), &chosen, now);
        let due = start() - lead(hours).duration();
        // The same for all of them: the lead may have changed meanwhile.
        let latest = start() - SignedDuration::from_mins(30);
        for now in [due - REMINDER_TOLERANCE, due, latest] {
            assert_eq!(check(now), Ok(()), "{hours} h, {now}");
        }
        let too_early = check(due - REMINDER_TOLERANCE - SECOND);
        assert_eq!(too_early, Err(EmailSkip::TooEarly));
        for now in [latest + SECOND, start() - SECOND] {
            assert_eq!(check(now), Err(EmailSkip::TooLate), "{hours} h, {now}");
        }
        assert_eq!(check(start()), Err(EmailSkip::Started));
        assert_eq!(check(Timestamp::MIN), Err(EmailSkip::TooEarly));
    }
    let cancelled = reminder.check(&cancelled(), &all(24), start() - DAY);
    assert_eq!(cancelled, Err(EmailSkip::Cancelled));
}

#[test]
fn an_email_that_was_turned_off_is_not_sent() {
    for email in BookingEmail::ALL {
        let booking = if email == BookingEmail::Cancelled {
            cancelled()
        } else {
            booking()
        };
        let now = start() - DAY;
        let off = email.check(&booking, &without(email), now);
        assert_eq!(off, Err(EmailSkip::TurnedOff), "{email:?}");
        for other in BookingEmail::ALL
            .into_iter()
            .filter(|other| *other != email)
        {
            let on = email.check(&booking, &without(other), now);
            assert_eq!(on, Ok(()), "{email:?} without {other:?}");
        }
    }
}

#[test]
fn a_cancellation_is_told_only_while_it_matters() {
    let email = BookingEmail::Cancelled;
    assert_eq!(
        email.check(&cancelled(), &all(24), start() - SECOND),
        Ok(())
    );
    let late = email.check(&cancelled(), &all(24), start());
    assert_eq!(late, Err(EmailSkip::Started));
    let active = email.check(&booking(), &all(24), start() - SECOND);
    assert_eq!(active, Err(EmailSkip::NotCancelled));
}

fn jobs(
    change: BookingChange,
    chosen: EmailPreferences,
    now: Timestamp,
) -> Vec<(String, u128, Timestamp)> {
    let booking = BookingId::new(Uuid::from_u128(9));
    let ids = [Uuid::from_u128(1), Uuid::from_u128(2)];
    let jobs = change.email_jobs(booking, &chosen, now, ids).expect("jobs");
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
    let due = start() - DAY;
    for (change, news) in [
        (BookingChange::Booked(start()), "booking.confirmation"),
        (BookingChange::Rescheduled(start()), "booking.rescheduled"),
    ] {
        let now = due - SECOND;
        let expected = [
            (news.to_owned(), 1, now),
            ("booking.reminder".to_owned(), 2, due),
        ];
        assert_eq!(jobs(change, all(24), now), expected);
        // Not in the future any more: the news says it all.
        for now in [due, due + SECOND] {
            assert_eq!(jobs(change, all(24), now), [(news.to_owned(), 1, now)]);
        }
    }
    let first = BookingChange::Booked(Timestamp::MIN);
    assert_eq!(jobs(first, all(24), Timestamp::MIN).len(), 1, "overflow");
}

#[test]
fn a_cancellation_is_told_now() {
    let expected = [("booking.cancelled".to_owned(), 1, start())];
    assert_eq!(jobs(BookingChange::Cancelled, all(24), start()), expected);
}

#[test]
fn only_what_the_business_chose_is_stored() {
    use BookingEmail::{Cancelled, Confirmation, Reminder, Rescheduled};
    let now = start() - DAY * 30;
    let changes = [
        (BookingChange::Booked(start()), vec![Confirmation, Reminder]),
        (
            BookingChange::Rescheduled(start()),
            vec![Rescheduled, Reminder],
        ),
        (BookingChange::Cancelled, vec![Cancelled]),
    ];
    for (change, emails) in changes {
        let kinds = |chosen: EmailPreferences| -> Vec<String> {
            let jobs = jobs(change, chosen, now);
            jobs.into_iter().map(|(kind, ..)| kind).collect()
        };
        assert!(kinds(EmailPreferences::default()).is_empty());
        for off in BookingEmail::ALL {
            let expected = emails.iter().filter(|email| **email != off);
            let expected: Vec<_> = expected.map(|e| e.job_kind().to_string()).collect();
            assert_eq!(kinds(without(off)), expected, "{change:?} without {off:?}");
        }
    }
}

#[test]
fn a_reminder_is_due_when_the_business_chose_and_never_at_once() {
    let (id, about) = (JobId::new(Uuid::from_u128(1)), BookingId::new(Uuid::nil()));
    for hours in [1, 24, 168] {
        let due = start() - lead(hours).duration();
        let at = |now| {
            let job = reminder_job(id, about, start(), lead(hours), now).expect("valid");
            job.map(|job| (job.id, job.kind, job.run_at))
        };
        let kind = BookingEmail::Reminder.job_kind();
        assert_eq!(at(due - SECOND), Some((id, kind, due)));
        assert_eq!(at(due), None);
        assert_eq!(at(due + SECOND), None);
    }
}
