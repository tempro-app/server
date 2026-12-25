//! Preparing an email: decide on the current booking and store its token, in
//! one transaction.

use jiff::{SignedDuration, Timestamp};
use tempro_core::{
    AppointmentView, BookingChange, BookingEmail, BookingId, EmailAddress, EmailDecision,
    EmailPreferences, EmailRequest, EmailSkip, JobId, ManageToken, NEWS_LIMIT, NEWS_PERIOD,
    StorageError,
};
use uuid::Uuid;

use super::support::business::{Configured, all_emails, business, token};
use super::support::{Store, at, mins, now};

const PHONE: &str = "+34600111222";
/// The lead of a new business in these tests.
const DAY: SignedDuration = SignedDuration::from_hours(24);

fn request(b: &Configured, booking: BookingId, email: BookingEmail) -> EmailRequest {
    EmailRequest {
        tenant: b.fixture.tenant,
        booking,
        email,
        job: JobId::new(Uuid::new_v4()),
        now: now(),
        next: JobId::new(Uuid::new_v4()),
        token: fresh().hash(),
    }
}

fn fresh() -> ManageToken {
    token(Uuid::new_v4().as_u128())
}

fn reminder(b: &Configured, booking: BookingId, start: Timestamp) -> EmailRequest {
    EmailRequest {
        now: start - DAY,
        ..request(b, booking, BookingEmail::Reminder)
    }
}

fn skipped(reason: EmailSkip) -> EmailDecision {
    EmailDecision::Skip(reason)
}

fn sent(decision: &Result<EmailDecision, StorageError>) -> bool {
    matches!(decision, Ok(EmailDecision::Send(_)))
}

/// Every token of a booking is as good as the first one, and none replaces
/// another.
pub(super) async fn every_token_of_a_booking_manages_it<S: Store>(store: S) {
    let b = business(&store, 1).await;
    let other = business(&store, 1).await;
    let (tenant, original) = (b.fixture.tenant, fresh());
    let mut book = b.request(PHONE, at(9, 0), &[0]);
    book.record = Some(b.record(PHONE, &original));
    let booking = store.book(book).await.expect("book").appointment.booking;
    let expected = store.find_booking(tenant, booking).await.expect("find");

    let mut tokens = vec![original.hash()];
    let confirmation = request(&b, booking, BookingEmail::Confirmation);
    let retry = EmailRequest {
        token: fresh().hash(),
        ..confirmation
    };
    let moved = request(&b, booking, BookingEmail::Rescheduled);
    for request in [confirmation, retry, moved] {
        let decision = store.prepare_email(request).await;
        let details = Box::new(expected.clone().expect("booking"));
        assert_eq!(decision, Ok(EmailDecision::Send(details)));
        tokens.push(request.token);
    }
    assert_eq!(tokens.len(), 4);
    for token in tokens {
        let found = store.find_by_token(tenant, token).await;
        assert_eq!(found.as_ref(), Ok(&expected));
        let foreign = store.find_by_token(other.fixture.tenant, token).await;
        assert_eq!(foreign, Ok(None));
    }
    let unknown = store.find_by_token(tenant, fresh().hash()).await;
    assert_eq!(unknown, Ok(None));
}

pub(super) async fn a_skipped_email_stores_no_token<S: Store>(store: S) {
    let b = business(&store, 1).await;
    let other = business(&store, 1).await;
    let booked = b.book_for(&store, PHONE, at(9, 0), &[0]).await.appointment;
    let mut anonymous = b.request("+34600333444", at(10, 0), &[0]);
    let record = anonymous.record.as_mut().expect("record");
    record.customer.email = None;
    let anonymous = store.book(anonymous).await.expect("book").appointment;
    // An appointment without a booking row, as the blocks tests make them.
    let bare = store.book(b.fixture.book(at(11, 0), &[0])).await;
    let bare = bare.expect("book").appointment;

    let news = |booking| request(&b, booking, BookingEmail::Confirmation);
    let mut foreign = news(booked.booking);
    foreign.tenant = other.fixture.tenant;
    let mut late = news(booked.booking);
    late.now = at(9, 0);
    let mut held_up = reminder(&b, booked.booking, at(9, 0));
    held_up.now = at(9, 0) - mins(29);
    let cancellation = request(&b, booked.booking, BookingEmail::Cancelled);
    for (request, reason) in [
        (news(BookingId::new(Uuid::new_v4())), EmailSkip::NoBooking),
        (news(bare.booking), EmailSkip::NoBooking),
        (foreign, EmailSkip::NoBooking),
        (news(anonymous.booking), EmailSkip::NoAddress),
        (late, EmailSkip::Started),
        (held_up, EmailSkip::TooLate),
        (cancellation, EmailSkip::NotCancelled),
    ] {
        assert_eq!(store.prepare_email(request).await, Ok(skipped(reason)));
        let found = store.find_by_token(request.tenant, request.token).await;
        assert_eq!(found, Ok(None), "{reason:?}");
        let jobs = store.stored_jobs(request.tenant).await;
        assert_eq!(jobs, [], "{reason:?}");
    }

    store.cancel(b.fixture.cancel(booked.id)).await.expect("ok");
    let decision = store.prepare_email(news(booked.booking)).await;
    assert_eq!(decision, Ok(skipped(EmailSkip::Cancelled)));
    assert!(sent(&store.prepare_email(cancellation).await));
}

pub(super) async fn one_start_is_reminded_of_by_one_job<S: Store>(store: S) {
    let b = business(&store, 1).await;
    let booked = b.book_for(&store, PHONE, at(9, 0), &[0]).await.appointment;
    let first = reminder(&b, booked.booking, at(9, 0));
    assert!(sent(&store.prepare_email(first).await));
    // The same job may try again, with another token.
    let retry = EmailRequest {
        token: fresh().hash(),
        ..first
    };
    assert!(sent(&store.prepare_email(retry).await));
    let second = reminder(&b, booked.booking, at(9, 0));
    let again = store.prepare_email(second).await;
    assert_eq!(again, Ok(skipped(EmailSkip::AlreadyReminded)));
    // Other emails, and other starts, are not repetitions.
    let news = request(&b, booked.booking, BookingEmail::Confirmation);
    assert!(sent(&store.prepare_email(news).await));
    let news = request(&b, booked.booking, BookingEmail::Confirmation);
    assert!(sent(&store.prepare_email(news).await));

    let moved = b.fixture.reschedule(booked.id, 0, at(15, 0));
    store.reschedule(moved).await.expect("move");
    let due = reminder(&b, booked.booking, at(15, 0));
    assert!(sent(&store.prepare_email(due).await));
}

pub(super) async fn simultaneous_reminders_make_one<S: Store>(store: S) {
    let b = business(&store, 1).await;
    let booked = b.book_for(&store, PHONE, at(9, 0), &[0]).await.appointment;
    let tasks: Vec<_> = (0..8)
        .map(|_| {
            let (store, request) = (store.clone(), reminder(&b, booked.booking, at(9, 0)));
            tokio::spawn(async move { store.prepare_email(request).await })
        })
        .collect();
    let mut sending = 0;
    for task in tasks {
        let decision = task.await.expect("task");
        if sent(&decision) {
            sending += 1;
        } else {
            assert_eq!(decision, Ok(skipped(EmailSkip::AlreadyReminded)));
        }
    }
    assert_eq!(sending, 1);
}

async fn book_as<S: Store>(store: &S, b: &Configured, hour: i8, email: &str) -> AppointmentView {
    // A phone each: the limit is not about them.
    let phone = format!("+346001112{hour}");
    let mut book = b.request(&phone, at(hour, 0), &[0]);
    let record = book.record.as_mut().expect("record");
    record.customer.email = Some(EmailAddress::new(email).expect("email"));
    store.book(book).await.expect("book").appointment
}

/// Somebody who books with the address of another person cannot fill their
/// mailbox by moving the booking.
pub(super) async fn one_address_gets_a_limited_number_of_news<S: Store>(store: S) {
    let b = business(&store, 1).await;
    let elsewhere = business(&store, 1).await;
    let first = book_as(&store, &b, 15, "Ana@Mail.example").await;
    let second = book_as(&store, &b, 16, "ana@mail.EXAMPLE").await;
    let neighbour = book_as(&store, &b, 17, "anna@mail.example").await;
    let foreign = book_as(&store, &elsewhere, 15, "ana@mail.example").await;
    let began = at(15, 0) - SignedDuration::from_hours(30);
    let news = |b: &Configured, booking, email, now| EmailRequest {
        now,
        ..request(b, booking, email)
    };
    let retry = |request: EmailRequest, now| EmailRequest {
        now,
        token: fresh().hash(),
        ..request
    };

    let mut sending = Vec::new();
    for n in 0..NEWS_LIMIT {
        let email = [BookingEmail::Confirmation, BookingEmail::Rescheduled][n as usize % 2];
        let booking = [first.booking, second.booking][n as usize % 2];
        let request = news(&b, booking, email, began);
        assert!(sent(&store.prepare_email(request).await), "{n}");
        // Another attempt of the same job is not another email.
        let again = retry(request, began);
        assert!(sent(&store.prepare_email(again).await), "{n}");
        sending.push(request);
    }

    // The next one is not sent, whichever the booking, until a day passes.
    let day_later = began + NEWS_PERIOD;
    let just_before = day_later - SignedDuration::from_secs(1);
    for now in [began, just_before] {
        for booking in [first.booking, second.booking] {
            let request = news(&b, booking, BookingEmail::Rescheduled, now);
            let decision = store.prepare_email(request).await;
            assert_eq!(decision, Ok(skipped(EmailSkip::TooMany)));
            let found = store.find_by_token(request.tenant, request.token).await;
            assert_eq!(found, Ok(None));
        }
    }
    // Those that were let through may try again.
    let again = retry(sending[0], just_before);
    assert!(sent(&store.prepare_email(again).await));
    // Other people, and other businesses, have their own count.
    let other = news(&b, neighbour.booking, BookingEmail::Confirmation, began);
    assert!(sent(&store.prepare_email(other).await));
    let other = news(
        &elsewhere,
        foreign.booking,
        BookingEmail::Confirmation,
        began,
    );
    assert!(sent(&store.prepare_email(other).await));
    // A cancellation counts too, and reminders do not.
    let due = reminder(&b, first.booking, at(15, 0));
    assert!(sent(&store.prepare_email(due).await));
    let cancelled = b.fixture.cancel(second.id);
    store.cancel(cancelled).await.expect("cancel");
    let goodbye = news(&b, second.booking, BookingEmail::Cancelled, began);
    let decision = store.prepare_email(goodbye).await;
    assert_eq!(decision, Ok(skipped(EmailSkip::TooMany)));

    // Only the second attempt of the first job is recent now, and the
    // reminder, which does not count.
    for _ in 1..NEWS_LIMIT {
        let request = news(&b, first.booking, BookingEmail::Rescheduled, day_later);
        assert!(sent(&store.prepare_email(request).await));
    }
    let last = news(&b, first.booking, BookingEmail::Rescheduled, day_later);
    let decision = store.prepare_email(last).await;
    assert_eq!(decision, Ok(skipped(EmailSkip::TooMany)));
}

/// Booking and cancelling in a loop is no way around the limit.
pub(super) async fn cancellations_count_and_stop_at_the_limit<S: Store>(store: S) {
    let b = business(&store, 1).await;
    let only = EmailPreferences {
        cancelled: true,
        ..EmailPreferences::default()
    };
    let mut gone = Vec::new();
    for hour in [15, 16] {
        let booked = book_as(&store, &b, hour, "ana@mail.example").await;
        store.cancel(b.fixture.cancel(booked.id)).await.expect("ok");
        gone.push(booked.booking);
    }
    b.choose(&store, only).await;
    let began = at(15, 0) - DAY * 2;
    let goodbye = |n: u32, now| EmailRequest {
        now,
        ..request(&b, gone[n as usize % 2], BookingEmail::Cancelled)
    };
    let mut first = None;
    for n in 0..NEWS_LIMIT {
        let request = goodbye(n, began);
        assert!(sent(&store.prepare_email(request).await), "{n}");
        first.get_or_insert(request);
    }
    for n in 0..2 {
        let decision = store.prepare_email(goodbye(n, began)).await;
        assert_eq!(decision, Ok(skipped(EmailSkip::TooMany)));
    }
    let retry = EmailRequest {
        token: fresh().hash(),
        ..first.expect("one")
    };
    assert!(sent(&store.prepare_email(retry).await));
    let later = goodbye(0, began + NEWS_PERIOD);
    assert!(sent(&store.prepare_email(later).await));
}

/// More jobs than the limit may have been let through: at the same moment, or
/// as here because time passed. None of them is dropped while it waits for the
/// mail server.
pub(super) async fn whoever_was_let_through_may_always_try_again<S: Store>(store: S) {
    let b = business(&store, 1).await;
    let booked = book_as(&store, &b, 15, "ana@mail.example").await;
    let began = at(15, 0) - DAY * 2;
    let later = began + NEWS_PERIOD;
    let news = |now| EmailRequest {
        now,
        ..request(&b, booked.booking, BookingEmail::Rescheduled)
    };
    let mut waiting = Vec::new();
    for now in [began, later] {
        for n in 0..NEWS_LIMIT {
            let request = news(now);
            assert!(sent(&store.prepare_email(request).await), "{n}");
            waiting.push(request);
        }
    }
    for _ in 0..2 {
        for (n, request) in waiting.iter().enumerate() {
            let retry = EmailRequest {
                now: later + mins(1),
                token: fresh().hash(),
                ..*request
            };
            assert!(sent(&store.prepare_email(retry).await), "{n}");
        }
    }
    let decision = store.prepare_email(news(later + mins(1))).await;
    assert_eq!(decision, Ok(skipped(EmailSkip::TooMany)));
}

/// Whatever the queue already holds when the business changes its mind.
pub(super) async fn an_email_that_was_turned_off_is_not_sent<S: Store>(store: S) {
    let b = business(&store, 1).await;
    let going = b.book_for(&store, PHONE, at(9, 0), &[0]).await.appointment;
    let gone = b.book_for(&store, PHONE, at(10, 0), &[0]).await.appointment;
    store.cancel(b.fixture.cancel(gone.id)).await.expect("ok");
    let request = |email| {
        let booking = if email == BookingEmail::Cancelled {
            gone.booking
        } else {
            going.booking
        };
        EmailRequest {
            now: at(9, 0) - DAY,
            ..request(&b, booking, email)
        }
    };
    for off in BookingEmail::ALL {
        let mut chosen = all_emails(24);
        match off {
            BookingEmail::Confirmation => chosen.confirmation = false,
            BookingEmail::Reminder => chosen.reminder = None,
            BookingEmail::Rescheduled => chosen.rescheduled = false,
            BookingEmail::Cancelled => chosen.cancelled = false,
        }
        b.choose(&store, chosen).await;
        let refused = request(off);
        let decision = store.prepare_email(refused).await;
        assert_eq!(decision, Ok(skipped(EmailSkip::TurnedOff)), "{off:?}");
        let found = store.find_by_token(refused.tenant, refused.token).await;
        assert_eq!(found, Ok(None), "{off:?}");
        let others = BookingEmail::ALL.into_iter().filter(|email| *email != off);
        for other in others.filter(|email| *email != BookingEmail::Reminder) {
            let decision = store.prepare_email(request(other)).await;
            assert!(sent(&decision), "{other:?} without {off:?}");
        }
    }
    b.choose(&store, EmailPreferences::default()).await;
    for email in BookingEmail::ALL {
        let decision = store.prepare_email(request(email)).await;
        assert_eq!(decision, Ok(skipped(EmailSkip::TurnedOff)), "{email:?}");
    }
    assert_eq!(store.stored_jobs(b.fixture.tenant).await, []);
}

/// `(id, kind, due)` of everything in the queue.
async fn queue<S: Store>(store: &S, b: &Configured) -> Vec<(JobId, String, i64)> {
    let jobs = store.stored_jobs(b.fixture.tenant).await;
    jobs.into_iter()
        .map(|job| (job.id, job.kind, job.run_at))
        .collect()
}

fn waiting(request: &EmailRequest, due: Timestamp) -> (JobId, String, i64) {
    let kind = BookingEmail::Reminder.job_kind();
    (request.next, kind.to_string(), due.as_second())
}

/// A job is stored for the lead of the moment, and the lead changes.
pub(super) async fn a_reminder_follows_the_lead_of_the_business<S: Store>(store: S) {
    let hours = SignedDuration::from_hours;
    let b = business(&store, 1).await;
    let booked = b.book_for(&store, PHONE, at(9, 0), &[0]).await.appointment;

    // Shorter: the job that was waiting comes too early.
    b.choose(&store, all_emails(3)).await;
    let early = reminder(&b, booked.booking, at(9, 0));
    let decision = store.prepare_email(early).await;
    assert_eq!(decision, Ok(skipped(EmailSkip::TooEarly)));
    let expected = [waiting(&early, at(9, 0) - hours(3))];
    assert_eq!(queue(&store, &b).await, expected);
    let found = store.find_by_token(early.tenant, early.token).await;
    assert_eq!(found, Ok(None));

    // Longer: it comes later than the business wants, and is sent.
    b.choose(&store, all_emails(48)).await;
    let late = EmailRequest {
        job: early.next,
        ..reminder(&b, booked.booking, at(9, 0))
    };
    assert!(sent(&store.prepare_email(late).await));
    assert_eq!(queue(&store, &b).await, expected);

    // Reminded already: nothing waits for the new time.
    b.choose(&store, all_emails(1)).await;
    let decision = store
        .prepare_email(reminder(&b, booked.booking, at(9, 0)))
        .await;
    assert_eq!(decision, Ok(skipped(EmailSkip::AlreadyReminded)));
    assert_eq!(queue(&store, &b).await, expected);
}

/// The booking moved where nobody stored a job for its new start.
pub(super) async fn a_reminder_that_is_too_early_waits_for_its_time<S: Store>(store: S) {
    let b = business(&store, 1).await;
    let booked = b.book_for(&store, PHONE, at(9, 0), &[0]).await.appointment;
    let moved = b.fixture.reschedule(booked.id, 0, at(15, 0));
    store.reschedule(moved).await.expect("move");
    let early = reminder(&b, booked.booking, at(9, 0));
    let decision = store.prepare_email(early).await;
    assert_eq!(decision, Ok(skipped(EmailSkip::TooEarly)));
    let expected = [waiting(&early, at(15, 0) - DAY)];
    assert_eq!(queue(&store, &b).await, expected);

    // When its time comes, and even a little before, it stores no other.
    let next = EmailRequest {
        job: early.next,
        now: at(15, 0) - DAY - mins(1),
        ..reminder(&b, booked.booking, at(15, 0))
    };
    assert!(sent(&store.prepare_email(next).await));
    assert_eq!(queue(&store, &b).await, expected);
}

/// Each move stores a job, and those that come too early store more.
pub(super) async fn several_moves_end_in_one_reminder<S: Store>(store: S) {
    let b = business(&store, 1).await;
    let booked = b.book_for(&store, PHONE, at(9, 0), &[0]).await.appointment;
    let mut starts = vec![at(9, 0)];
    for (hour, change) in [(11, false), (13, true), (16, true)] {
        let start = at(hour, 0);
        let mut moved = b.fixture.reschedule(booked.id, 0, start);
        if change {
            let ids = [Uuid::new_v4(), Uuid::new_v4()];
            let jobs = BookingChange::Rescheduled(start).email_jobs(
                booked.booking,
                &all_emails(24),
                start - DAY * 2,
                ids,
            );
            moved.jobs = jobs.expect("jobs");
        }
        store.reschedule(moved).await.expect("move");
        starts.push(start);
    }
    // The first one is not in the queue: these tests book without jobs.
    let (last, mut sending) = (at(16, 0), 0);
    let first = reminder(&b, booked.booking, starts[0]);
    let decision = store.prepare_email(first).await;
    assert_eq!(decision, Ok(skipped(EmailSkip::TooEarly)));
    let mut done = Vec::new();
    loop {
        let kind = BookingEmail::Reminder.job_kind().to_string();
        let jobs = queue(&store, &b).await;
        let pending = |(id, of, _): &&(JobId, String, i64)| *of == kind && !done.contains(id);
        let Some((id, _, due)) = jobs.iter().find(pending).cloned() else {
            break;
        };
        done.push(id);
        let request = EmailRequest {
            job: id,
            now: Timestamp::from_second(due).expect("timestamp"),
            ..request(&b, booked.booking, BookingEmail::Reminder)
        };
        let decision = store.prepare_email(request).await;
        if sent(&decision) {
            sending += 1;
            assert_eq!(request.now, last - DAY);
        }
    }
    assert_eq!(sending, 1);
    // Two of the moves, and one for each that came too early.
    assert_eq!(done.len(), 4);
}

/// The mail server was away when the reminder was due, and the lead got
/// shorter before the next attempt.
pub(super) async fn a_reminder_that_was_begun_is_finished<S: Store>(store: S) {
    let b = business(&store, 1).await;
    let booked = b.book_for(&store, PHONE, at(9, 0), &[0]).await.appointment;
    let first = reminder(&b, booked.booking, at(9, 0));
    assert!(sent(&store.prepare_email(first).await));
    b.choose(&store, all_emails(2)).await;
    let retry = EmailRequest {
        now: first.now + mins(1),
        token: fresh().hash(),
        ..first
    };
    assert!(sent(&store.prepare_email(retry).await));
    assert_eq!(queue(&store, &b).await, []);
}
