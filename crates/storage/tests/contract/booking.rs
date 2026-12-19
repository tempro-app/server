//! Booking: double booking, any-professional picks and engine rejections.

use std::collections::BTreeSet;

use tempro_core::{Rejection, StaffId, StorageError, TenantId};
use uuid::Uuid;

use super::support::{Store, appointments, at, fixture, mins, service};
use super::taken;

pub(super) async fn hundred_concurrent_bookings_of_one_interval_store_one<S: Store>(store: S) {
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

pub(super) async fn overlapping_bookings_on_different_grids_store_one<S: Store>(store: S) {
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

pub(super) async fn concurrent_any_professional_bookings_never_overlap_per_professional<
    S: Store,
>(
    store: S,
) {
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

pub(super) async fn any_professional_falls_through_to_the_next_candidate<S: Store>(store: S) {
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

pub(super) async fn adjacent_bookings_do_not_conflict<S: Store>(store: S) {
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

pub(super) async fn engine_rejections_pass_through_without_storing_anything<S: Store>(store: S) {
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

pub(super) async fn malformed_and_unknown_requests_fail_cleanly<S: Store>(store: S) {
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
