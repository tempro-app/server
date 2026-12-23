//! Preparing an email: decide on the current booking and store its token, in
//! one transaction.

use jiff::Timestamp;
use tempro_core::{
    BookingEmail, BookingId, EmailDecision, EmailRequest, EmailSkip, JobId, ManageToken,
    REMINDER_LEAD, StorageError,
};
use uuid::Uuid;

use super::support::business::{Configured, business, token};
use super::support::{Store, at, mins, now};

const PHONE: &str = "+34600111222";

fn request(b: &Configured, booking: BookingId, email: BookingEmail) -> EmailRequest {
    EmailRequest {
        tenant: b.fixture.tenant,
        booking,
        email,
        job: JobId::new(Uuid::new_v4()),
        now: now(),
        token: email.has_manage_link().then(|| fresh().hash()),
    }
}

fn fresh() -> ManageToken {
    token(Uuid::new_v4().as_u128())
}

fn reminder(b: &Configured, booking: BookingId, start: Timestamp) -> EmailRequest {
    EmailRequest {
        now: start - REMINDER_LEAD,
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
        token: Some(fresh().hash()),
        ..confirmation
    };
    let moved = request(&b, booking, BookingEmail::Rescheduled);
    for request in [confirmation, retry, moved] {
        let decision = store.prepare_email(request).await;
        let details = Box::new(expected.clone().expect("booking"));
        assert_eq!(decision, Ok(EmailDecision::Send(details)));
        tokens.extend(request.token);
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
    let mut early = reminder(&b, booked.booking, at(9, 0));
    early.now = at(9, 0) - REMINDER_LEAD - mins(2);
    let cancellation = request(&b, booked.booking, BookingEmail::Cancelled);
    for (request, reason) in [
        (news(BookingId::new(Uuid::new_v4())), EmailSkip::NoBooking),
        (news(bare.booking), EmailSkip::NoBooking),
        (foreign, EmailSkip::NoBooking),
        (news(anonymous.booking), EmailSkip::NoAddress),
        (late, EmailSkip::Started),
        (early, EmailSkip::TooEarly),
        (cancellation, EmailSkip::NotCancelled),
    ] {
        assert_eq!(store.prepare_email(request).await, Ok(skipped(reason)));
        if let Some(token) = request.token {
            let found = store.find_by_token(request.tenant, token).await;
            assert_eq!(found, Ok(None), "{reason:?}");
        }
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
        token: Some(fresh().hash()),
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
