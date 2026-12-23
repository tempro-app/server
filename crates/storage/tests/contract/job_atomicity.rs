//! Jobs stored by a command: with it or not at all.

use tempro_core::{EntryStatus, JobId, StorageError};

use super::support::jobs::job;
use super::support::{
    Fixture, Store, appointments, at, business_user, fixture, idempotency, mins, now,
};
use super::taken;

async fn stored<S: Store>(store: &S, f: &Fixture) -> Vec<JobId> {
    let jobs = store.stored_jobs(f.tenant).await;
    jobs.iter().map(|job| job.id).collect()
}

pub(super) async fn every_command_stores_its_jobs_once<S: Store>(store: S) {
    let f = fixture(&store, 1).await;
    let mut expected = Vec::new();
    let mut fresh = || {
        // One minute apart, so they are listed in this order.
        let next = job(now() + mins(i64::try_from(expected.len()).expect("few")));
        expected.push(next.id);
        (vec![next], expected.clone())
    };

    let mut book = f.book(at(9, 0), &[0]);
    book.idempotency = Some(idempotency(1, business_user(1), 1));
    let (jobs, booked_jobs) = fresh();
    book.jobs = jobs;
    let booked = store.book(book.clone()).await.expect("book");
    assert_eq!(stored(&store, &f).await, booked_jobs);
    // The retry carries fresh ids, as the caller creates them per request.
    book.jobs = vec![job(now())];
    assert!(store.book(book).await.expect("replay").replayed);
    assert_eq!(stored(&store, &f).await, booked_jobs);

    let id = booked.appointment.id;
    let mut reschedule = f.reschedule(id, 0, at(10, 0));
    reschedule.idempotency = Some(idempotency(2, business_user(1), 1));
    let (jobs, moved_jobs) = fresh();
    reschedule.jobs = jobs;
    store.reschedule(reschedule.clone()).await.expect("move");
    assert_eq!(stored(&store, &f).await, moved_jobs);
    reschedule.jobs = vec![job(now())];
    assert!(store.reschedule(reschedule).await.expect("replay").replayed);
    assert_eq!(stored(&store, &f).await, moved_jobs);

    let mut cancel = f.cancel(id);
    cancel.idempotency = Some(idempotency(3, business_user(1), 1));
    let (jobs, cancelled_jobs) = fresh();
    cancel.jobs = jobs;
    store.cancel(cancel.clone()).await.expect("cancel");
    assert_eq!(stored(&store, &f).await, cancelled_jobs);
    cancel.jobs = vec![job(now())];
    assert!(store.cancel(cancel).await.expect("replay").replayed);
    assert_eq!(stored(&store, &f).await, cancelled_jobs);

    // Not a replay, but nothing happened either.
    let mut again = f.cancel(id);
    again.jobs = vec![job(now())];
    let again = store.cancel(again).await.expect("cancel again");
    assert_eq!(again.appointment.status, EntryStatus::Cancelled);
    assert_eq!(stored(&store, &f).await, cancelled_jobs);
}

pub(super) async fn a_command_that_fails_stores_no_job<S: Store>(store: S) {
    let f = fixture(&store, 1).await;
    store.book(f.book(at(9, 0), &[0])).await.expect("blocker");
    let victim = store.book(f.book(at(10, 0), &[0])).await.expect("victim");

    let mut book = f.book(at(9, 0), &[0]);
    book.jobs = vec![job(now())];
    assert_eq!(store.book(book).await, Err(taken()));
    let mut reschedule = f.reschedule(victim.appointment.id, 0, at(9, 0));
    reschedule.jobs = vec![job(now())];
    assert_eq!(store.reschedule(reschedule).await, Err(taken()));
    let mut cancel = f.cancel(tempro_core::AppointmentId::new(uuid::Uuid::new_v4()));
    cancel.jobs = vec![job(now())];
    assert_eq!(store.cancel(cancel).await, Err(StorageError::NotFound));
    assert!(stored(&store, &f).await.is_empty());
}

/// Not even with a key: nothing changed, so there is no news to tell.
pub(super) async fn moving_to_the_same_start_stores_no_job<S: Store>(store: S) {
    let f = fixture(&store, 1).await;
    let booked = store.book(f.book(at(9, 0), &[0])).await.expect("book");
    let id = booked.appointment.id;
    let mut same = f.reschedule(id, 0, at(9, 0));
    same.jobs = vec![job(now())];
    let moved = store.reschedule(same.clone()).await.expect("the same");
    assert_eq!(moved.appointment, booked.appointment);
    same.idempotency = Some(idempotency(1, business_user(1), 1));
    store.reschedule(same).await.expect("the same");
    assert_eq!(stored(&store, &f).await, []);

    // Away and back are two changes.
    let mut expected = Vec::new();
    for (minute, start) in [at(10, 0), at(9, 0)].into_iter().enumerate() {
        let news = job(now() + mins(i64::try_from(minute).expect("few")));
        expected.push(news.id);
        let mut change = f.reschedule(id, 0, start);
        change.jobs = vec![news];
        store.reschedule(change).await.expect("move");
        assert_eq!(stored(&store, &f).await, expected);
    }
}

pub(super) async fn a_job_that_cannot_be_stored_undoes_the_command<S: Store>(store: S) {
    let f = fixture(&store, 1).await;
    let existing = job(now());
    let enqueued = store.enqueue(f.tenant, vec![existing.clone()]).await;
    enqueued.expect("enqueue");
    // The second insert fails: neither the first job nor the command stay.
    let jobs = || vec![job(now()), existing.clone()];
    let undone = |error| matches!(error, Err(StorageError::Backend(_)));

    let mut book = f.book(at(9, 0), &[0]);
    book.jobs = jobs();
    book.idempotency = Some(idempotency(1, business_user(1), 1));
    assert!(undone(store.book(book).await));
    assert_eq!(store.count_entries(f.tenant).await, 0);
    assert_eq!(store.count_keys(f.tenant).await, 0);

    let booked = store.book(f.book(at(9, 0), &[0])).await.expect("book");
    let before = appointments(&store, &f, 0).await;
    let mut reschedule = f.reschedule(booked.appointment.id, 0, at(11, 0));
    reschedule.jobs = jobs();
    assert!(undone(store.reschedule(reschedule).await));
    let mut cancel = f.cancel(booked.appointment.id);
    cancel.jobs = jobs();
    assert!(undone(store.cancel(cancel).await));
    let after = appointments(&store, &f, 0).await;
    assert_eq!(after, before, "still booked at the same time");
    assert_eq!(stored(&store, &f).await, [existing.id]);
}
