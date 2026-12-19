//! The storage contract, run against real databases on both backends.
//!
//! Every scenario is written once, generic over the adapter, and instantiated
//! for SQLite and PostgreSQL by `contract_tests!` at the bottom.

#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::type_complexity,
    clippy::unwrap_used
)]

mod support;

use std::collections::BTreeSet;

use support::{
    Fixture, Store, appointments, at, business_user, fixture, idempotency, mins, now, range,
    service,
};
use tempro_core::{
    AppointmentId, BlockId, BlockRequest, Caller, EntryStatus, Rejection, StaffId, StorageError,
    TenantId,
};
use uuid::Uuid;

fn taken() -> StorageError {
    StorageError::Rejected(Rejection::Taken)
}

// ------------------------------------------------------------ double booking

async fn hundred_concurrent_bookings_of_one_interval_store_one<S: Store>(store: S) {
    let f = fixture(&store, 1).await;
    let mut tasks = Vec::new();
    for _ in 0..100 {
        let (store, request) = (store.clone(), f.book(at(9, 0), &[0]));
        tasks.push(tokio::spawn(async move { store.book(request).await }));
    }
    let mut stored = 0;
    for task in tasks {
        match task.await.expect("task") {
            Ok(outcome) => {
                assert!(!outcome.replayed);
                stored += 1;
            }
            Err(error) => assert_eq!(error, taken()),
        }
    }
    assert_eq!(stored, 1);
    assert_eq!(appointments(&store, &f, 0).await.len(), 1);
    assert_eq!(store.count_entries(f.tenant).await, 1);
}

async fn overlapping_bookings_on_different_grids_store_one<S: Store>(store: S) {
    let f = fixture(&store, 1).await;
    // 30 minutes at :15 and at :20 overlap whatever the grid; repeat the pair
    // over several hours, all racing at once.
    let mut tasks = Vec::new();
    for hour in 9..17 {
        for minute in [15, 20] {
            let (store, request) = (store.clone(), f.book(at(hour, minute), &[0]));
            tasks.push(tokio::spawn(async move { store.book(request).await }));
        }
    }
    for task in tasks {
        if let Err(error) = task.await.expect("task") {
            assert_eq!(error, taken());
        }
    }
    let stored = appointments(&store, &f, 0).await;
    assert_eq!(stored.len(), 8, "exactly one of each pair");
    for pair in stored.windows(2) {
        assert!(pair[0].2 <= pair[1].0, "stored appointments overlap");
    }
}

async fn concurrent_any_professional_bookings_never_overlap_per_professional<S: Store>(store: S) {
    let f = fixture(&store, 3).await;
    let mut tasks = Vec::new();
    // Twelve customers want 09:00 from "any" of three professionals.
    for _ in 0..12 {
        let (store, request) = (store.clone(), f.book(at(9, 0), &[0, 1, 2]));
        tasks.push(tokio::spawn(async move { store.book(request).await }));
    }
    let mut staff = BTreeSet::new();
    for task in tasks {
        match task.await.expect("task") {
            Ok(outcome) => assert!(staff.insert(outcome.appointment.staff)),
            Err(error) => assert_eq!(error, taken()),
        }
    }
    assert_eq!(staff.len(), 3, "each professional took exactly one");

    // Staggered starts on a five-minute grid: whatever wins, nobody overlaps.
    let mut tasks = Vec::new();
    for i in 0..45 {
        let start = at(11, 0) + mins(i64::from(i % 9) * 5);
        let (store, request) = (store.clone(), f.book(start, &[0, 1, 2]));
        tasks.push(tokio::spawn(async move { store.book(request).await }));
    }
    for task in tasks {
        if let Err(error) = task.await.expect("task") {
            assert_eq!(error, taken());
        }
    }
    for member in 0..3 {
        let stored = appointments(&store, &f, member).await;
        assert!(
            stored.len() >= 2,
            "staff {member} took fewer than two bookings"
        );
        for pair in stored.windows(2) {
            assert!(
                pair[0].2 <= pair[1].0,
                "stored appointments of staff {member} overlap"
            );
        }
    }
}

async fn any_professional_falls_through_to_the_next_candidate<S: Store>(store: S) {
    let f = fixture(&store, 2).await;
    let first = store.book(f.book(at(9, 0), &[0])).await.expect("first");
    let second = store.book(f.book(at(9, 0), &[0, 1])).await.expect("second");
    assert_eq!(first.appointment.staff, f.id(0));
    assert_eq!(second.appointment.staff, f.id(1));
    assert_eq!(
        store
            .book(f.book(at(9, 0), &[0, 1]))
            .await
            .expect_err("full"),
        taken()
    );
    assert_eq!(store.count_entries(f.tenant).await, 2);
}

async fn adjacent_bookings_do_not_conflict<S: Store>(store: S) {
    let f = fixture(&store, 1).await;
    store.book(f.book(at(9, 0), &[0])).await.expect("first");
    store
        .book(f.book(at(9, 30), &[0]))
        .await
        .expect("adjacent after");
    store
        .book(f.book(at(8, 30), &[0]))
        .await
        .expect("adjacent before");
    // The buffer is part of the blocked range: 09:00 + 30 + 10 blocks 09:30.
    let g = fixture(&store, 1).await;
    store
        .book(g.book_service(at(9, 0), &[0], service(30, 10)))
        .await
        .expect("with buffer");
    assert_eq!(
        store
            .book(g.book(at(9, 30), &[0]))
            .await
            .expect_err("inside the buffer"),
        taken()
    );
    store
        .book(g.book(at(9, 40), &[0]))
        .await
        .expect("after the buffer");
}

async fn engine_rejections_pass_through_without_storing_anything<S: Store>(store: S) {
    let f = fixture(&store, 1).await;
    let off_grid = store
        .book(f.book(at(9, 2), &[0]))
        .await
        .expect_err("off grid");
    assert_eq!(off_grid, StorageError::Rejected(Rejection::OffGrid));
    let mut early = f.book(at(9, 0), &[0]);
    early.now = at(9, 0) + mins(1);
    assert_eq!(
        store.book(early).await.expect_err("past"),
        StorageError::Rejected(Rejection::TooSoon)
    );
    let closed = store
        .book(f.book(at(21, 0), &[0]))
        .await
        .expect_err("closed");
    assert_eq!(
        closed,
        StorageError::Rejected(Rejection::OutsideWorkingHours)
    );
    assert_eq!(store.count_entries(f.tenant).await, 0);
}

async fn malformed_and_unknown_requests_fail_cleanly<S: Store>(store: S) {
    let f = fixture(&store, 1).await;
    let mut none = f.book(at(9, 0), &[0]);
    none.candidates.clear();
    assert!(matches!(
        store.book(none).await,
        Err(StorageError::InvalidRequest(_))
    ));
    let mut unknown = f.book(at(9, 0), &[0]);
    unknown.candidates[0].staff = StaffId::new(Uuid::new_v4());
    assert_eq!(
        store.book(unknown).await.expect_err("unknown"),
        StorageError::NotFound
    );
    let mut unknown_tenant = f.book(at(9, 0), &[0]);
    unknown_tenant.tenant = TenantId::new(Uuid::new_v4());
    assert_eq!(
        store.book(unknown_tenant).await.expect_err("tenant"),
        StorageError::NotFound
    );
    assert_eq!(
        store
            .create_staff(TenantId::new(Uuid::new_v4()), StaffId::new(Uuid::new_v4()))
            .await
            .expect_err("no tenant"),
        StorageError::NotFound
    );
    assert!(
        store.create_tenant(f.tenant).await.is_err(),
        "duplicate tenant"
    );
    assert_eq!(store.count_entries(f.tenant).await, 0);
}

// ------------------------------------------------------------- cancellation

async fn cancel_frees_the_interval_and_is_idempotent<S: Store>(store: S) {
    let f = fixture(&store, 1).await;
    let booked = store.book(f.book(at(9, 0), &[0])).await.expect("book");
    let id = booked.appointment.id;
    assert_eq!(
        store
            .book(f.book(at(9, 15), &[0]))
            .await
            .expect_err("taken"),
        taken()
    );

    let cancelled = store.cancel(f.cancel(id)).await.expect("cancel");
    assert_eq!(cancelled.appointment.status, EntryStatus::Cancelled);
    assert_eq!(
        cancelled.appointment.appointment,
        booked.appointment.appointment
    );
    // Cancelling again changes nothing and still succeeds.
    let again = store.cancel(f.cancel(id)).await.expect("cancel again");
    assert_eq!(again.appointment, cancelled.appointment);

    // The interval is free in the same instant; the cancelled row is kept.
    store.book(f.book(at(9, 15), &[0])).await.expect("rebook");
    assert_eq!(store.count_entries(f.tenant).await, 2);
    assert_eq!(appointments(&store, &f, 0).await.len(), 1);

    let unknown = AppointmentId::new(Uuid::new_v4());
    assert_eq!(
        store.cancel(f.cancel(unknown)).await.expect_err("unknown"),
        StorageError::NotFound
    );
}

async fn a_cancelled_appointment_cannot_be_restored<S: Store>(store: S) {
    let f = fixture(&store, 1).await;
    let booked = store.book(f.book(at(9, 0), &[0])).await.expect("book");
    store
        .cancel(f.cancel(booked.appointment.id))
        .await
        .expect("cancel");
    assert!(!store.try_restore(f.tenant, booked.appointment.id).await);
}

// ------------------------------------------------------------- rescheduling

async fn reschedule_updates_in_place_and_keeps_the_snapshot<S: Store>(store: S) {
    let f = fixture(&store, 1).await;
    let booked = store
        .book(f.book_service(at(9, 0), &[0], service(30, 10)))
        .await
        .expect("book");
    let id = booked.appointment.id;
    // 09:20 overlaps the appointment's own old range: it must not conflict
    // with itself.
    let moved = store
        .reschedule(f.reschedule(id, 0, at(9, 20)))
        .await
        .expect("move");
    assert_eq!(moved.appointment.id, id);
    assert_eq!(moved.appointment.booking, booked.appointment.booking);
    let appointment = moved.appointment.appointment;
    assert_eq!(appointment.start(), at(9, 20));
    assert_eq!(appointment.service_range().duration(), mins(30));
    assert_eq!(appointment.buffer_after(), mins(10));
    assert_eq!(
        store.count_entries(f.tenant).await,
        1,
        "updated, not reinserted"
    );
    assert_eq!(
        appointments(&store, &f, 0).await,
        [(at(9, 20), at(9, 50), at(10, 0))]
    );
    // Moving away frees the old interval.
    store
        .reschedule(f.reschedule(id, 0, at(11, 0)))
        .await
        .expect("move again");
    store
        .book(f.book(at(9, 0), &[0]))
        .await
        .expect("old interval is free");

    // An explicit service change takes the new timing.
    let mut change = f.reschedule(id, 0, at(14, 0));
    change.service = Some(service(60, 0));
    let changed = store.reschedule(change).await.expect("service change");
    assert_eq!(
        changed.appointment.appointment.service_range().duration(),
        mins(60)
    );
    assert_eq!(changed.appointment.appointment.buffer_after(), mins(0));
}

async fn a_failed_reschedule_leaves_the_original_intact<S: Store>(store: S) {
    let f = fixture(&store, 1).await;
    store.book(f.book(at(9, 0), &[0])).await.expect("blocker");
    let victim = store.book(f.book(at(10, 0), &[0])).await.expect("victim");
    let id = victim.appointment.id;
    let before = appointments(&store, &f, 0).await;

    let on_blocker = store
        .reschedule(f.reschedule(id, 0, at(9, 15)))
        .await
        .expect_err("taken");
    assert_eq!(on_blocker, taken());
    let closed = store
        .reschedule(f.reschedule(id, 0, at(22, 0)))
        .await
        .expect_err("closed");
    assert_eq!(
        closed,
        StorageError::Rejected(Rejection::OutsideWorkingHours)
    );
    let off_grid = store
        .reschedule(f.reschedule(id, 0, at(10, 2)))
        .await
        .expect_err("grid");
    assert_eq!(off_grid, StorageError::Rejected(Rejection::OffGrid));

    assert_eq!(appointments(&store, &f, 0).await, before);
    assert_eq!(store.count_entries(f.tenant).await, 2);
}

async fn reschedule_rejects_cancelled_unknown_and_foreign_appointments<S: Store>(store: S) {
    let f = fixture(&store, 2).await;
    let booked = store.book(f.book(at(9, 0), &[0])).await.expect("book");
    let id = booked.appointment.id;
    // Belongs to staff 0, not 1.
    assert_eq!(
        store
            .reschedule(f.reschedule(id, 1, at(10, 0)))
            .await
            .expect_err("other staff"),
        StorageError::NotFound
    );
    assert_eq!(
        store
            .reschedule(f.reschedule(AppointmentId::new(Uuid::new_v4()), 0, at(10, 0)))
            .await
            .expect_err("unknown"),
        StorageError::NotFound
    );
    store.cancel(f.cancel(id)).await.expect("cancel");
    assert_eq!(
        store
            .reschedule(f.reschedule(id, 0, at(10, 0)))
            .await
            .expect_err("cancelled"),
        StorageError::NotActive
    );
    assert!(appointments(&store, &f, 0).await.is_empty());
}

// ------------------------------------------------------------------- blocks

fn block(f: &Fixture, from: (i8, i8), to: (i8, i8)) -> BlockRequest {
    BlockRequest {
        tenant: f.tenant,
        staff: f.id(0),
        block: BlockId::new(Uuid::new_v4()),
        range: range(at(from.0, from.1), at(to.0, to.1)),
    }
}

async fn blocks_merge_overlapping_blocks_and_keep_adjacent_ones<S: Store>(store: S) {
    let f = fixture(&store, 1).await;
    let first = store
        .create_block(block(&f, (12, 0), (13, 0)))
        .await
        .expect("first");
    assert!(first.merged.is_empty());
    let second = store
        .create_block(block(&f, (12, 30), (14, 0)))
        .await
        .expect("second");
    assert_eq!(second.merged, [first.block]);
    assert_eq!(second.range, range(at(12, 0), at(14, 0)));
    // Touching is not overlapping: stays a separate block.
    let third = store
        .create_block(block(&f, (14, 0), (15, 0)))
        .await
        .expect("third");
    assert!(third.merged.is_empty());
    // A request covering several blocks swallows all of them.
    let wide = store
        .create_block(block(&f, (11, 0), (16, 0)))
        .await
        .expect("wide");
    assert_eq!(wide.merged.len(), 2);
    assert_eq!(wide.range, range(at(11, 0), at(16, 0)));

    let loaded = store
        .load_agenda(f.tenant, f.id(0), Fixture::window())
        .await
        .expect("agenda");
    assert_eq!(loaded.blocks, [range(at(11, 0), at(16, 0))]);
    // Blocks are removed from the working time.
    assert_eq!(
        store
            .book(f.book(at(12, 0), &[0]))
            .await
            .expect_err("blocked"),
        StorageError::Rejected(Rejection::OutsideWorkingHours)
    );
}

async fn blocking_over_an_active_appointment_lists_the_conflicts<S: Store>(store: S) {
    let f = fixture(&store, 1).await;
    let early = store.book(f.book(at(9, 0), &[0])).await.expect("early");
    let late = store.book(f.book(at(9, 30), &[0])).await.expect("late");
    store
        .book(f.book(at(11, 0), &[0]))
        .await
        .expect("outside the block");

    let error = store
        .create_block(block(&f, (8, 30), (10, 0)))
        .await
        .expect_err("conflict");
    let StorageError::BlockConflict(conflicts) = error else {
        panic!("expected a conflict, got {error:?}");
    };
    let ids: BTreeSet<_> = conflicts.iter().map(|c| c.id).collect();
    assert_eq!(
        ids,
        BTreeSet::from([early.appointment.id, late.appointment.id])
    );
    assert_eq!(
        store.count_entries(f.tenant).await,
        3,
        "nothing was written"
    );

    // Once the appointments move away the block fits.
    store
        .cancel(f.cancel(early.appointment.id))
        .await
        .expect("cancel");
    store
        .cancel(f.cancel(late.appointment.id))
        .await
        .expect("cancel");
    store
        .create_block(block(&f, (8, 30), (10, 0)))
        .await
        .expect("block");
}

async fn concurrent_overlapping_blocks_end_up_merged<S: Store>(store: S) {
    let f = fixture(&store, 1).await;
    let mut tasks = Vec::new();
    // Chained ranges [12:00+10i, 12:30+10i): each overlaps its neighbours.
    for i in 0..10_i64 {
        let request = BlockRequest {
            tenant: f.tenant,
            staff: f.id(0),
            block: BlockId::new(Uuid::new_v4()),
            range: range(at(12, 0) + mins(10 * i), at(12, 30) + mins(10 * i)),
        };
        let store = store.clone();
        tasks.push(tokio::spawn(
            async move { store.create_block(request).await },
        ));
    }
    for task in tasks {
        task.await.expect("task").expect("every block succeeds");
    }
    let loaded = store
        .load_agenda(f.tenant, f.id(0), Fixture::window())
        .await
        .expect("agenda");
    assert_eq!(loaded.blocks, [range(at(12, 0), at(14, 0))]);
}

async fn blocks_of_unknown_staff_are_not_found<S: Store>(store: S) {
    let f = fixture(&store, 1).await;
    let mut request = block(&f, (12, 0), (13, 0));
    request.staff = StaffId::new(Uuid::new_v4());
    assert_eq!(
        store.create_block(request).await.expect_err("unknown"),
        StorageError::NotFound
    );
}

// ------------------------------------------------------------ agenda loading

async fn agenda_loading_uses_interval_intersection<S: Store>(store: S) {
    let f = fixture(&store, 1).await;
    // A vacation that started days before the window and one far away.
    for (from, to) in [
        (at(0, 0) - mins(60 * 24 * 3), at(0, 0) + mins(60)),
        (at(0, 0) + mins(60 * 24 * 30), at(0, 0) + mins(60 * 24 * 31)),
    ] {
        store
            .create_block(BlockRequest {
                tenant: f.tenant,
                staff: f.id(0),
                block: BlockId::new(Uuid::new_v4()),
                range: range(from, to),
            })
            .await
            .expect("block");
    }
    store
        .book(f.book(at(9, 0), &[0]))
        .await
        .expect("appointment");

    let load = |window| store.load_agenda(f.tenant, f.id(0), window);
    let day = load(range(at(0, 0), at(0, 0) + mins(60 * 24)))
        .await
        .expect("day");
    assert_eq!(day.blocks.len(), 1, "the long block intersects the day");
    assert_eq!(day.appointments.len(), 1);

    // Half-open: touching a window from outside is not an intersection.
    let after_block = load(range(at(0, 0) + mins(60), at(9, 0))).await.expect("a");
    assert!(after_block.blocks.is_empty() && after_block.appointments.is_empty());
    let before_appointment = load(range(at(8, 0), at(9, 0))).await.expect("b");
    assert!(before_appointment.appointments.is_empty());
    let after_appointment = load(range(at(9, 30), at(10, 0))).await.expect("c");
    assert!(after_appointment.appointments.is_empty());
    let inside = load(range(at(9, 29), at(10, 0))).await.expect("d");
    assert_eq!(inside.appointments.len(), 1);
}

// --------------------------------------------------------------- idempotency

async fn an_idempotent_retry_returns_the_stored_response<S: Store>(store: S) {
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
    let cancelled = store.cancel(cancel).await.expect("cancel");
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

async fn the_same_key_with_another_payload_is_a_client_error<S: Store>(store: S) {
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

async fn idempotency_keys_are_scoped_by_tenant_operation_and_caller<S: Store>(store: S) {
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

async fn an_expired_key_is_reclaimed_and_never_replays_its_stale_response<S: Store>(store: S) {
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

async fn concurrent_duplicates_receive_the_stored_response<S: Store>(store: S) {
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

async fn a_failed_command_releases_its_idempotency_claim<S: Store>(store: S) {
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

async fn the_stored_response_holds_identifiers_and_times_only<S: Store>(store: S) {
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

// ------------------------------------------------- configuration and tenants

async fn a_stale_configuration_version_is_rejected<S: Store>(store: S) {
    let f = fixture(&store, 1).await;
    assert_eq!(store.config_version(f.tenant, f.id(0)).await.expect("v"), 0);
    assert_eq!(
        store
            .bump_config_version(f.tenant, f.id(0))
            .await
            .expect("bump"),
        1
    );
    assert_eq!(
        store.book(f.book(at(9, 0), &[0])).await.expect_err("stale"),
        StorageError::StaleConfiguration {
            expected: 0,
            current: 1
        }
    );
    assert_eq!(store.count_entries(f.tenant).await, 0);
    let mut current = f.book(at(9, 0), &[0]);
    current.candidates[0].config_version = 1;
    store.book(current).await.expect("current configuration");
    let unknown = StaffId::new(Uuid::new_v4());
    assert_eq!(
        store
            .bump_config_version(f.tenant, unknown)
            .await
            .expect_err("unknown"),
        StorageError::NotFound
    );
    assert_eq!(
        store
            .config_version(f.tenant, unknown)
            .await
            .expect_err("unknown"),
        StorageError::NotFound
    );
}

async fn the_same_staff_id_in_two_tenants_never_conflicts<S: Store>(store: S) {
    let a = fixture(&store, 1).await;
    let b_tenant = TenantId::new(Uuid::new_v4());
    store.create_tenant(b_tenant).await.expect("tenant b");
    // The very same staff id, registered in the other tenant.
    store
        .create_staff(b_tenant, a.id(0))
        .await
        .expect("same staff id");
    let b = Fixture {
        tenant: b_tenant,
        staff: a.staff.clone(),
    };

    let (first, second) = tokio::join!(
        store.book(a.book(at(9, 0), &[0])),
        store.book(b.book(at(9, 0), &[0]))
    );
    first.expect("tenant a");
    second.expect("tenant b");
    assert_eq!(appointments(&store, &a, 0).await.len(), 1);
    assert_eq!(appointments(&store, &b, 0).await.len(), 1);
    assert_eq!(store.count_entries(a.tenant).await, 1);
    assert_eq!(store.count_entries(b.tenant).await, 1);
}

async fn no_command_reads_or_writes_across_tenants<S: Store>(store: S) {
    let a = fixture(&store, 1).await;
    let b = fixture(&store, 1).await;
    let booked = store.book(a.book(at(9, 0), &[0])).await.expect("book");
    let id = booked.appointment.id;

    // Tenant b names tenant a's appointment and staff: nothing is found.
    assert_eq!(
        store.cancel(b.cancel(id)).await.expect_err("cancel"),
        StorageError::NotFound
    );
    let mut cross_move = b.reschedule(id, 0, at(10, 0));
    cross_move.staff = a.staff[0].clone();
    assert_eq!(
        store.reschedule(cross_move).await.expect_err("move"),
        StorageError::NotFound
    );
    let mut cross_book = b.book(at(11, 0), &[0]);
    cross_book.candidates = a.staff.clone();
    assert_eq!(
        store.book(cross_book).await.expect_err("book"),
        StorageError::NotFound
    );
    let mut cross_block = block(&a, (12, 0), (13, 0));
    cross_block.tenant = b.tenant;
    assert_eq!(
        store.create_block(cross_block).await.expect_err("block"),
        StorageError::NotFound
    );
    let seen = store
        .load_agenda(b.tenant, a.id(0), Fixture::window())
        .await
        .expect("agenda");
    assert!(seen.appointments.is_empty());

    // Tenant a's appointment is untouched.
    assert_eq!(appointments(&store, &a, 0).await.len(), 1);
    assert_eq!(store.count_entries(a.tenant).await, 1);
    assert_eq!(store.count_entries(b.tenant).await, 0);
}

macro_rules! contract_tests {
    ($($name:ident),+ $(,)?) => {
        mod sqlite {
            $(
                #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
                async fn $name() {
                    let env = super::support::sqlite().await;
                    super::$name(env.store.clone()).await;
                }
            )+
        }

        mod postgres {
            $(
                #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
                async fn $name() {
                    let Some(env) = super::support::postgres().await else { return };
                    super::$name(env.store.clone()).await;
                }
            )+
        }
    };
}

contract_tests!(
    hundred_concurrent_bookings_of_one_interval_store_one,
    overlapping_bookings_on_different_grids_store_one,
    concurrent_any_professional_bookings_never_overlap_per_professional,
    any_professional_falls_through_to_the_next_candidate,
    adjacent_bookings_do_not_conflict,
    engine_rejections_pass_through_without_storing_anything,
    malformed_and_unknown_requests_fail_cleanly,
    cancel_frees_the_interval_and_is_idempotent,
    a_cancelled_appointment_cannot_be_restored,
    reschedule_updates_in_place_and_keeps_the_snapshot,
    a_failed_reschedule_leaves_the_original_intact,
    reschedule_rejects_cancelled_unknown_and_foreign_appointments,
    blocks_merge_overlapping_blocks_and_keep_adjacent_ones,
    blocking_over_an_active_appointment_lists_the_conflicts,
    concurrent_overlapping_blocks_end_up_merged,
    blocks_of_unknown_staff_are_not_found,
    agenda_loading_uses_interval_intersection,
    an_idempotent_retry_returns_the_stored_response,
    the_same_key_with_another_payload_is_a_client_error,
    idempotency_keys_are_scoped_by_tenant_operation_and_caller,
    an_expired_key_is_reclaimed_and_never_replays_its_stale_response,
    concurrent_duplicates_receive_the_stored_response,
    a_failed_command_releases_its_idempotency_claim,
    the_stored_response_holds_identifiers_and_times_only,
    a_stale_configuration_version_is_rejected,
    the_same_staff_id_in_two_tenants_never_conflicts,
    no_command_reads_or_writes_across_tenants,
);
