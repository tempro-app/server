//! Idempotency keys: replays, conflicts, scope, expiry and release.

use std::collections::BTreeSet;

use tempro_core::{AppointmentId, Caller, StorageError};
use uuid::Uuid;

use super::support::{Store, appointments, at, business_user, fixture, idempotency, mins, now};
use super::taken;

pub(super) async fn an_idempotent_retry_returns_the_stored_response<S: Store>(store: S) {
    let f = fixture(&store, 1).await;
    let key = idempotency(1, business_user(1), 7);
    let mut first = f.book(at(9, 0), &[0]);
    first.idempotency = Some(key);
    let stored = store.book(first).await.expect("first");
    assert!(!stored.replayed);

    // The retry carries fresh ids (the server generates them per request).
    let mut retry = f.book(at(9, 0), &[0]);
    retry.idempotency = Some(key);
    let replay = store.book(retry).await.expect("retry");
    assert!(replay.replayed);
    assert_eq!(replay.appointment, stored.appointment);
    assert_eq!(store.count_entries(f.tenant).await, 1);
    assert_eq!(store.count_keys(f.tenant).await, 1);

    // Replays also work for cancel and reschedule.
    let id = stored.appointment.id;
    let mut cancel = f.cancel(id);
    cancel.idempotency = Some(idempotency(2, business_user(1), 8));
    let cancelled = store.cancel(cancel.clone()).await.expect("cancel");
    assert!(!cancelled.replayed);
    let replay = store.cancel(cancel).await.expect("cancel retry");
    assert!(replay.replayed);
    assert_eq!(replay.appointment, cancelled.appointment);

    let fresh = store.book(f.book(at(11, 0), &[0])).await.expect("fresh");
    let mut moving = f.reschedule(fresh.appointment.id, 0, at(12, 0));
    moving.idempotency = Some(idempotency(3, business_user(1), 9));
    let moved = store.reschedule(moving.clone()).await.expect("move");
    // The retry is replayed even though the appointment is no longer at 11:00.
    let replay = store.reschedule(moving).await.expect("move retry");
    assert!(replay.replayed);
    assert_eq!(replay.appointment, moved.appointment);
    assert_eq!(
        appointments(&store, &f, 0).await,
        [(at(12, 0), at(12, 30), at(12, 30))]
    );
}

pub(super) async fn the_same_key_with_another_payload_is_a_client_error<S: Store>(store: S) {
    let f = fixture(&store, 1).await;
    let mut first = f.book(at(9, 0), &[0]);
    first.idempotency = Some(idempotency(1, business_user(1), 1));
    store.book(first).await.expect("first");
    let mut other = f.book(at(10, 0), &[0]);
    other.idempotency = Some(idempotency(1, business_user(1), 2));
    assert_eq!(
        store.book(other).await.expect_err("422"),
        StorageError::PayloadMismatch
    );
    assert_eq!(
        appointments(&store, &f, 0).await.len(),
        1,
        "the command did not run"
    );
    assert_eq!(store.count_keys(f.tenant).await, 1);
}

pub(super) async fn idempotency_keys_are_scoped_by_tenant_operation_and_caller<S: Store>(store: S) {
    let f = fixture(&store, 1).await;
    let other_tenant = fixture(&store, 1).await;
    let key = |caller| Some(idempotency(5, caller, 1));

    let mut a = f.book(at(9, 0), &[0]);
    a.idempotency = key(business_user(1));
    let a = store.book(a).await.expect("user 1");
    // Same key, other caller: independent claim, the command runs.
    let mut b = f.book(at(10, 0), &[0]);
    b.idempotency = key(business_user(2));
    assert!(!store.book(b).await.expect("user 2").replayed);
    let mut anonymous = f.book(at(11, 0), &[0]);
    anonymous.idempotency = key(Caller::Anonymous);
    assert!(!store.book(anonymous).await.expect("anonymous").replayed);
    // Same key, other tenant.
    let mut c = other_tenant.book(at(9, 0), &[0]);
    c.idempotency = key(business_user(1));
    assert!(!store.book(c).await.expect("other tenant").replayed);
    // Same key, other operation.
    let mut cancel = f.cancel(a.appointment.id);
    cancel.idempotency = key(business_user(1));
    assert!(!store.cancel(cancel).await.expect("cancel").replayed);

    assert_eq!(store.count_keys(f.tenant).await, 4);
    assert_eq!(store.count_keys(other_tenant.tenant).await, 1);
}

pub(super) async fn an_expired_key_is_reclaimed_and_never_replays_its_stale_response<S: Store>(
    store: S,
) {
    let f = fixture(&store, 1).await;
    let key = idempotency(9, business_user(1), 1);
    let mut first = f.book(at(9, 0), &[0]);
    first.idempotency = Some(key);
    let stored = store.book(first).await.expect("first");

    // Just before the 24 h expiry the key still replays.
    let mut almost = f.book(at(10, 0), &[0]);
    almost.idempotency = Some(key);
    almost.now = now() + mins(24 * 60 - 1);
    assert!(store.book(almost).await.expect("still live").replayed);

    // At expiry the key is reclaimed in the claiming statement: the command
    // runs again, even with another payload, and gets a new response.
    let mut later = f.book(at(10, 0), &[0]);
    later.idempotency = Some(idempotency(9, business_user(1), 2));
    later.now = now() + mins(24 * 60);
    let fresh = store.book(later).await.expect("reclaimed");
    assert!(!fresh.replayed);
    assert_ne!(fresh.appointment.id, stored.appointment.id);
    assert_eq!(fresh.appointment.appointment.start(), at(10, 0));
    assert_eq!(
        store.count_keys(f.tenant).await,
        1,
        "reclaimed, not duplicated"
    );

    // The reclaimed key now replays its new response.
    let mut retry = f.book(at(10, 0), &[0]);
    retry.idempotency = Some(idempotency(9, business_user(1), 2));
    retry.now = now() + mins(24 * 60 + 1);
    let replay = store.book(retry).await.expect("replay");
    assert!(replay.replayed);
    assert_eq!(replay.appointment, fresh.appointment);
}

pub(super) async fn concurrent_duplicates_receive_the_stored_response<S: Store>(store: S) {
    let f = fixture(&store, 1).await;
    let key = idempotency(11, business_user(1), 3);
    let mut tasks = Vec::new();
    for _ in 0..20 {
        let mut request = f.book(at(9, 0), &[0]);
        request.idempotency = Some(key);
        let store = store.clone();
        tasks.push(tokio::spawn(async move { store.book(request).await }));
    }
    let mut outcomes = Vec::new();
    for task in tasks {
        outcomes.push(task.await.expect("task").expect("duplicates never fail"));
    }
    assert_eq!(outcomes.iter().filter(|o| !o.replayed).count(), 1);
    let ids: BTreeSet<_> = outcomes.iter().map(|o| o.appointment.id).collect();
    assert_eq!(ids.len(), 1, "everyone got the one stored appointment");
    assert_eq!(store.count_entries(f.tenant).await, 1);
    assert_eq!(store.count_keys(f.tenant).await, 1);
}

pub(super) async fn a_failed_command_releases_its_idempotency_claim<S: Store>(store: S) {
    let f = fixture(&store, 1).await;
    let blocker = store.book(f.book(at(9, 0), &[0])).await.expect("blocker");
    let key = idempotency(21, business_user(1), 4);
    let mut failing = f.book(at(9, 0), &[0]);
    failing.idempotency = Some(key);
    assert_eq!(store.book(failing).await.expect_err("taken"), taken());
    assert_eq!(store.count_keys(f.tenant).await, 0, "the claim rolled back");

    // The retry runs the command again once the interval is free.
    store
        .cancel(f.cancel(blocker.appointment.id))
        .await
        .expect("cancel");
    let mut retry = f.book(at(9, 0), &[0]);
    retry.idempotency = Some(key);
    let booked = store.book(retry).await.expect("retry");
    assert!(!booked.replayed);
    assert_eq!(store.count_keys(f.tenant).await, 1);

    // Failures of cancel and reschedule release their claims too.
    let mut missing = f.cancel(AppointmentId::new(Uuid::new_v4()));
    missing.idempotency = Some(idempotency(22, business_user(1), 4));
    assert_eq!(
        store.cancel(missing).await.expect_err("unknown"),
        StorageError::NotFound
    );
    let mut stale = f.reschedule(booked.appointment.id, 0, at(13, 0));
    stale.idempotency = Some(idempotency(23, business_user(1), 4));
    stale.staff.config_version = 99;
    assert_eq!(
        store.reschedule(stale).await.expect_err("stale"),
        StorageError::StaleConfiguration {
            expected: 99,
            current: 0
        }
    );
    assert_eq!(store.count_keys(f.tenant).await, 1);
}

pub(super) async fn the_stored_response_holds_identifiers_and_times_only<S: Store>(store: S) {
    let f = fixture(&store, 1).await;
    let mut request = f.book(at(9, 0), &[0]);
    request.idempotency = Some(idempotency(31, business_user(1), 5));
    store.book(request).await.expect("book");
    let json = store
        .stored_response(f.tenant)
        .await
        .expect("a stored response");
    let value: serde_json::Value = serde_json::from_str(&json).expect("json");
    let keys: BTreeSet<_> = value.as_object().expect("object").keys().cloned().collect();
    let expected: BTreeSet<_> = [
        "appointment_id",
        "booking_id",
        "staff_id",
        "start",
        "service_end",
        "blocked_until",
        "status",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    assert_eq!(keys, expected, "no token, link or free-form field");
    assert!(!json.to_lowercase().contains("token"));
}
