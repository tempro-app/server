//! Bookings made by customers: atomicity, phone limit, notice and tokens.

use std::sync::Arc;

use tempro_core::{
    BookRequest, BookingDetails, Caller, CancelRequest, EntryStatus, Operation, RescheduleRequest,
    ServiceId, StorageError,
};
use tokio::sync::Barrier;
use tokio::task::JoinSet;
use uuid::Uuid;

use super::support::business::{Configured, business, customer_policy, token};
use super::support::{Store, at, idempotency, mins, now};
use super::taken;

const ANA: &str = "+34600111222";
const EVA: &str = "+34600333444";

async fn by_token<S: Store>(store: &S, b: &Configured, n: u128) -> Option<BookingDetails> {
    store
        .find_by_token(b.fixture.tenant, token(n).hash())
        .await
        .expect("lookup")
}

fn with_token(b: &Configured, phone: &str, request: BookRequest, n: u128) -> BookRequest {
    BookRequest {
        record: Some(b.record(phone, &token(n))),
        ..request
    }
}

pub(super) async fn the_booking_row_and_the_appointment_are_stored_together<S: Store>(store: S) {
    let b = business(&store, 1).await;
    let request = with_token(&b, ANA, b.fixture.book(at(9, 0), &[0]), 1);
    let record = request.record.clone().expect("record");
    let outcome = store.book(request).await.expect("book");

    let details = by_token(&store, &b, 1).await.expect("stored");
    assert_eq!(details.appointment, outcome.appointment);
    assert_eq!(details.service, record.service);
    assert_eq!(details.customer, record.customer);
    assert_eq!(details.source, record.source);
    let name = details.staff_name.as_ref().expect("staff name");
    assert_eq!(name.as_str(), "Marta");
    let by_id = store
        .find_booking(b.fixture.tenant, outcome.appointment.booking)
        .await;
    assert_eq!(by_id, Ok(Some(details)));

    // The snapshot survives a change of the service.
    let mut changed = b.service.clone();
    changed.price_minor = 9_900;
    store
        .save_service(b.fixture.tenant, changed)
        .await
        .expect("service");
    let details = by_token(&store, &b, 1).await.expect("stored");
    assert_eq!(details.service.price.amount_minor, 1_500);

    // A rejected booking stores neither.
    let mut again = b.request(EVA, at(9, 0), &[0]);
    again.candidates[0].config_version += 1;
    assert_eq!(store.book(again).await, Err(taken()));
    assert_eq!(store.count_bookings(b.fixture.tenant).await, 1);
    assert_eq!(store.count_entries(b.fixture.tenant).await, 1);
}

pub(super) async fn a_failed_booking_row_rolls_back_the_appointment<S: Store>(store: S) {
    let b = business(&store, 1).await;
    let tenant = b.fixture.tenant;
    let mut unknown_service = b.request(ANA, at(9, 0), &[0]);
    let record = unknown_service.record.as_mut().expect("record");
    record.service.id = ServiceId::new(Uuid::new_v4());
    unknown_service.idempotency = Some(idempotency(1, Caller::Anonymous, 1));
    let result = store.book(unknown_service).await;
    assert_eq!(result, Err(StorageError::NotFound));
    assert_eq!(store.count_entries(tenant).await, 0, "no appointment");
    assert_eq!(store.count_keys(tenant).await, 0, "no idempotency claim");

    // The same token twice: the second appointment must not survive alone.
    let first = with_token(&b, ANA, b.fixture.book(at(9, 0), &[0]), 1);
    store.book(first).await.expect("book");
    let second = with_token(&b, EVA, b.fixture.book(at(10, 0), &[0]), 1);
    let error = store.book(second).await.expect_err("duplicate token");
    assert!(matches!(error, StorageError::Backend(_)), "{error}");
    assert!(!error.to_string().contains(EVA), "{error}");
    assert_eq!(store.count_entries(tenant).await, 1);
    assert_eq!(store.count_bookings(tenant).await, 1);
}

pub(super) async fn one_phone_holds_a_limited_number_of_future_bookings<S: Store>(store: S) {
    let b = business(&store, 1).await;
    let first = b.book_for(&store, ANA, at(9, 0), &[0]).await;
    b.book_for(&store, ANA, at(10, 0), &[0]).await;
    let limited = Err(StorageError::PhoneLimitReached);
    assert_eq!(b.try_book(&store, ANA, at(11, 0), &[0]).await, limited);
    assert_eq!(store.count_entries(b.fixture.tenant).await, 2);

    // Other phones and other businesses have their own count.
    b.book_for(&store, EVA, at(11, 0), &[0]).await;
    let other = business(&store, 1).await;
    other.book_for(&store, ANA, at(9, 0), &[0]).await;

    // Cancelling frees one.
    let cancel = b.fixture.cancel(first.appointment.id);
    store.cancel(cancel).await.expect("cancel");
    b.book_for(&store, ANA, at(12, 0), &[0]).await;
    assert_eq!(b.try_book(&store, ANA, at(13, 0), &[0]).await, limited);

    // So does the start of an appointment: only later ones count.
    let mut later = b.request(ANA, at(13, 0), &[0]);
    later.now = at(10, 0) - mins(1);
    assert_eq!(store.book(later.clone()).await, limited);
    later.now = at(10, 0);
    store.book(later).await.expect("one already started");
}

pub(super) async fn an_unbookable_start_does_not_reveal_the_phone_limit<S: Store>(store: S) {
    let b = business(&store, 1).await;
    b.book_for(&store, ANA, at(9, 0), &[0]).await;
    b.book_for(&store, ANA, at(10, 0), &[0]).await;
    // Taken, off the grid, closed and in the past.
    for start in [at(9, 0), at(11, 1), at(23, 0), now() - mins(60)] {
        let limited = b.try_book(&store, ANA, start, &[0]).await;
        assert!(matches!(limited, Err(StorageError::Rejected(_))), "{start}");
        assert_eq!(limited, b.try_book(&store, EVA, start, &[0]).await);
    }
    let bookable = b.try_book(&store, ANA, at(11, 0), &[0]).await;
    assert_eq!(bookable, Err(StorageError::PhoneLimitReached));
    assert_eq!(store.count_entries(b.fixture.tenant).await, 2);
}

/// Books every request at once; returns how many were accepted. The others
/// must have been refused for the phone limit, not by a deadlock.
async fn race<S: Store>(store: &S, requests: Vec<BookRequest>) -> usize {
    let start = Arc::new(Barrier::new(requests.len()));
    let mut tasks = JoinSet::new();
    for request in requests {
        let (store, start) = (store.clone(), start.clone());
        tasks.spawn(async move {
            start.wait().await;
            store.book(request).await
        });
    }
    let results = tasks.join_all().await;
    for error in results.iter().filter_map(|r| r.as_ref().err()) {
        assert_eq!(*error, StorageError::PhoneLimitReached);
    }
    results.iter().filter(|r| r.is_ok()).count()
}

/// Every request names another professional, so no two share a staff lock:
/// only the lock of the phone serializes them.
pub(super) async fn the_phone_limit_holds_across_professionals_under_concurrency<S: Store>(
    store: S,
) {
    const STAFF: usize = 10;
    for _ in 0..5 {
        let b = business(&store, STAFF).await;
        let requests = (0..STAFF).map(|i| b.request(ANA, at(9, 0), &[i]));
        assert_eq!(race(&store, requests.collect()).await, 2);
        assert_eq!(store.count_bookings(b.fixture.tenant).await, 2);
        assert_eq!(store.count_entries(b.fixture.tenant).await, 2);
    }
}

/// Candidate lists in every order, mixed with single professionals: the
/// locks are taken in one global order, so nothing deadlocks.
pub(super) async fn staff_and_phone_locks_never_deadlock<S: Store>(store: S) {
    const STAFF: usize = 6;
    let b = business(&store, STAFF).await;
    let requests = (0..30).map(|i| {
        let mut who: Vec<usize> = (0..STAFF).collect();
        who.rotate_left(i % STAFF);
        if i % 2 == 0 {
            who.reverse();
        }
        let who = if i % 3 == 0 { who } else { vec![i % STAFF] };
        let hour = 8 + i8::try_from(i % 10).expect("small");
        b.request(ANA, at(hour, 0), &who)
    });
    assert_eq!(race(&store, requests.collect()).await, 2);
    assert_eq!(store.count_bookings(b.fixture.tenant).await, 2);
}

pub(super) async fn customers_need_the_minimum_notice<S: Store>(store: S) {
    let b = business(&store, 1).await;
    let id = b
        .book_for(&store, ANA, at(12, 0), &[0])
        .await
        .appointment
        .id;
    let policy = Some(customer_policy());
    let reschedule = |now, start| RescheduleRequest {
        now,
        customer_policy: policy,
        ..b.fixture.reschedule(id, 0, start)
    };
    let cancel = |now| CancelRequest {
        now,
        customer_policy: policy,
        ..b.fixture.cancel(id)
    };
    // Two hours of notice before 12:00.
    let late = at(10, 1);
    let too_late = StorageError::NoticeTooShort;
    assert_eq!(
        store.reschedule(reschedule(late, at(15, 0))).await,
        Err(too_late.clone())
    );
    assert_eq!(store.cancel(cancel(late)).await, Err(too_late.clone()));

    // On the bound it works, and the notice then counts from the new start.
    let moved = store
        .reschedule(reschedule(at(10, 0), at(15, 0)))
        .await
        .expect("in time");
    assert_eq!(moved.appointment.appointment.start(), at(15, 0));
    assert_eq!(store.cancel(cancel(at(13, 1))).await, Err(too_late));

    // The business is not bound by the notice.
    let own = CancelRequest {
        now: at(14, 59),
        ..b.fixture.cancel(id)
    };
    let cancelled = store.cancel(own).await.expect("the business can");
    assert_eq!(cancelled.appointment.status, EntryStatus::Cancelled);
}

pub(super) async fn cancelling_twice_succeeds_whatever_the_notice<S: Store>(store: S) {
    let b = business(&store, 1).await;
    let id = b
        .book_for(&store, ANA, at(12, 0), &[0])
        .await
        .appointment
        .id;
    let cancel = |now| CancelRequest {
        now,
        customer_policy: Some(customer_policy()),
        ..b.fixture.cancel(id)
    };
    let first = store.cancel(cancel(now())).await.expect("cancel");
    let again = store.cancel(cancel(at(11, 59))).await.expect("again");
    assert_eq!(again, first);
    assert_eq!(again.appointment.status, EntryStatus::Cancelled);
}

pub(super) async fn a_manage_token_only_works_in_its_tenant_and_follows_the_booking<S: Store>(
    store: S,
) {
    let (a, b) = (business(&store, 1).await, business(&store, 1).await);
    let request = with_token(&a, ANA, a.fixture.book(at(9, 0), &[0]), 1);
    let id = store.book(request).await.expect("book").appointment.id;
    assert!(by_token(&store, &b, 1).await.is_none(), "another tenant");
    assert!(by_token(&store, &a, 2).await.is_none(), "unknown");

    let week = mins(7 * 24 * 60);
    let details = by_token(&store, &a, 1).await.expect("found");
    assert_eq!(details.token_expiry(), at(9, 30) + week);
    let moved = a.fixture.reschedule(id, 0, at(17, 0));
    store.reschedule(moved).await.expect("move");
    let details = by_token(&store, &a, 1).await.expect("found");
    assert_eq!(details.token_expiry(), at(17, 30) + week);

    // A cancelled booking can still be looked up.
    store.cancel(a.fixture.cancel(id)).await.expect("cancel");
    let details = by_token(&store, &a, 1).await.expect("found");
    assert_eq!(details.appointment.status, EntryStatus::Cancelled);
}

pub(super) async fn a_replay_survives_a_new_configuration_and_a_past_slot<S: Store>(store: S) {
    let b = business(&store, 1).await;
    let key = idempotency(5, Caller::Anonymous, 1);
    let mut request = b.request(ANA, at(9, 0), &[0]);
    request.idempotency = Some(key);
    // Nothing to replay yet.
    let find = |now| store.find_replay(b.fixture.tenant, Operation::Book, key, now);
    assert_eq!(find(now()).await, Ok(None));
    let first = store.book(request.clone()).await.expect("book");

    // The service is gone, the version moved and the slot has passed.
    let mut retired = b.service.clone();
    retired.active = false;
    store
        .save_service(b.fixture.tenant, retired)
        .await
        .expect("service");
    assert_eq!(find(now()).await, Ok(Some(first.appointment)));
    request.now = now() + mins(24 * 60 - 1);
    request.start = now();
    let replay = store.book(request).await.expect("replay");
    assert!(replay.replayed);
    assert_eq!(replay.appointment, first.appointment);
    assert_eq!(store.count_bookings(b.fixture.tenant).await, 1);
}

pub(super) async fn a_replay_needs_the_same_payload_and_a_live_key<S: Store>(store: S) {
    let b = business(&store, 1).await;
    let mut request = b.request(ANA, at(9, 0), &[0]);
    request.idempotency = Some(idempotency(5, Caller::Anonymous, 1));
    store.book(request).await.expect("book");

    let find =
        |operation, request, now| store.find_replay(b.fixture.tenant, operation, request, now);
    let same = idempotency(5, Caller::Anonymous, 1);
    let other = idempotency(5, Caller::Anonymous, 2);
    assert_eq!(
        find(Operation::Book, other, now()).await,
        Err(StorageError::PayloadMismatch)
    );
    assert_eq!(find(Operation::Cancel, same, now()).await, Ok(None));
    let expiry = now() + mins(24 * 60);
    assert_eq!(find(Operation::Book, same, expiry).await, Ok(None));
    assert_eq!(find(Operation::Book, other, expiry).await, Ok(None));
}
