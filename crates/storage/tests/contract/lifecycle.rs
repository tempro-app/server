//! Cancelling and rescheduling stored appointments.

use tempro_core::{AppointmentId, EntryStatus, Rejection, StorageError};
use uuid::Uuid;

use super::support::{Store, appointments, at, fixture, mins, service};
use super::taken;

pub(super) async fn cancel_frees_the_interval_and_is_idempotent<S: Store>(store: S) {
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

pub(super) async fn a_cancelled_appointment_cannot_be_restored<S: Store>(store: S) {
    let f = fixture(&store, 1).await;
    let booked = store.book(f.book(at(9, 0), &[0])).await.expect("book");
    store
        .cancel(f.cancel(booked.appointment.id))
        .await
        .expect("cancel");
    assert!(!store.try_restore(f.tenant, booked.appointment.id).await);
}

// ------------------------------------------------------------- rescheduling

pub(super) async fn reschedule_updates_in_place_and_keeps_the_snapshot<S: Store>(store: S) {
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

pub(super) async fn a_failed_reschedule_leaves_the_original_intact<S: Store>(store: S) {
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

pub(super) async fn reschedule_rejects_cancelled_unknown_and_foreign_appointments<S: Store>(
    store: S,
) {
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
