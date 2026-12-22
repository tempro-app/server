//! The job queue: what is claimed, by whom, and how an attempt ends.

use std::collections::BTreeSet;
use std::num::NonZeroU32;

use jiff::SignedDuration;
use tempro_core::{
    ClaimedJob, JobErrorCode, JobId, JobKind, JobPayload, NewJob, Settlement, StorageError,
    TenantId,
};
use uuid::Uuid;

use super::support::jobs::{GREET, OTHER, claim, claim_at, job};
use super::support::{Store, fixture, mins, now};

const DOWN: JobErrorCode = JobErrorCode::new("smtp_unavailable");
const BROKEN: JobErrorCode = JobErrorCode::new("address_refused");

async fn claim_one<S: Store>(store: &S, at: jiff::Timestamp) -> ClaimedJob {
    let mut batch = store.claim(claim_at(at, 5)).await.expect("claim");
    assert!(batch.abandoned.is_empty());
    assert_eq!(batch.jobs.len(), 1);
    batch.jobs.remove(0)
}

fn ids(jobs: &[ClaimedJob]) -> Vec<JobId> {
    jobs.iter().map(|job| job.id).collect()
}

pub(super) async fn a_job_survives_a_restart_and_is_deleted_when_done<S: Store>(store: S) {
    let f = fixture(&store, 0).await;
    let new = job(now());
    let enqueued = store.enqueue(f.tenant, vec![new.clone()]).await;
    assert_eq!(enqueued, Ok(()));

    let store = store.reopen().await;
    let claimed = claim_one(&store, now()).await;
    let expected = ClaimedJob {
        id: new.id,
        tenant: f.tenant,
        kind: GREET,
        payload: new.payload,
        run_at: now(),
        attempt: 1,
        max_attempts: 3,
    };
    assert_eq!(claimed, expected);
    let stored = &store.stored_jobs(f.tenant).await[0];
    assert_eq!(stored.attempts, 1);
    assert_eq!(
        stored.locked_until,
        Some((now() + mins(1)).as_second()),
        "held in the database, not in memory"
    );

    let done = store.complete(claimed.claim()).await;
    assert_eq!(done, Ok(Settlement::Applied));
    assert!(store.stored_jobs(f.tenant).await.is_empty());
    let again = store.complete(claimed.claim()).await;
    assert_eq!(again, Ok(Settlement::LeaseLost));
}

pub(super) async fn a_held_job_is_claimed_again_only_once_its_lease_expired<S: Store>(store: S) {
    let f = fixture(&store, 0).await;
    let new = job(now());
    store.enqueue(f.tenant, vec![new]).await.expect("enqueue");
    let first = claim_one(&store, now()).await;

    let held = store.claim(claim_at(now() + mins(1) - secs(1), 5)).await;
    assert_eq!(held, Ok(tempro_core::ClaimedJobs::default()));
    // The first worker never came back.
    let second = claim_one(&store, now() + mins(1)).await;
    assert_eq!((second.id, second.attempt), (first.id, 2));
}

fn secs(seconds: i64) -> SignedDuration {
    SignedDuration::from_secs(seconds)
}

pub(super) async fn a_worker_that_lost_its_lease_cannot_settle_the_job<S: Store>(store: S) {
    let f = fixture(&store, 0).await;
    store
        .enqueue(f.tenant, vec![job(now())])
        .await
        .expect("enqueue");
    let late = claim_one(&store, now()).await.claim();
    let current = claim_one(&store, now() + mins(1)).await.claim();
    let before = store.stored_jobs(f.tenant).await;

    let lost = Ok(Settlement::LeaseLost);
    assert_eq!(store.complete(late).await, lost);
    assert_eq!(store.retry(late, now(), DOWN).await, lost);
    assert_eq!(store.fail(late, now(), BROKEN).await, lost);
    assert_eq!(store.stored_jobs(f.tenant).await, before);

    assert_eq!(store.complete(current).await, Ok(Settlement::Applied));
}

pub(super) async fn a_failed_attempt_waits_and_then_succeeds<S: Store>(store: S) {
    let f = fixture(&store, 0).await;
    store
        .enqueue(f.tenant, vec![job(now())])
        .await
        .expect("enqueue");
    let first = claim_one(&store, now()).await.claim();
    let retried = store.retry(first, now() + mins(5), DOWN).await;
    assert_eq!(retried, Ok(Settlement::Applied));
    // Nobody holds it any more, this attempt included.
    let twice = store.retry(first, now(), DOWN).await;
    assert_eq!(twice, Ok(Settlement::LeaseLost));

    let stored = &store.stored_jobs(f.tenant).await[0];
    assert_eq!(stored.run_at, (now() + mins(5)).as_second());
    assert_eq!(stored.locked_until, None);
    assert_eq!(stored.last_error.as_deref(), Some("smtp_unavailable"));

    let early = store.claim(claim_at(now() + mins(5) - secs(1), 5)).await;
    assert!(early.expect("claim").jobs.is_empty());
    let second = claim_one(&store, now() + mins(5)).await;
    assert_eq!(second.attempt, 2);
    let done = store.complete(second.claim()).await;
    assert_eq!(done, Ok(Settlement::Applied));
    assert!(store.stored_jobs(f.tenant).await.is_empty());
}

pub(super) async fn a_job_that_never_reports_back_ends_as_failed<S: Store>(store: S) {
    let f = fixture(&store, 0).await;
    let new = NewJob {
        max_attempts: NonZeroU32::new(2).expect("positive"),
        ..job(now())
    };
    let id = new.id;
    store.enqueue(f.tenant, vec![new]).await.expect("enqueue");
    let healthy = job(now() + mins(1));
    let healthy_id = healthy.id;
    store
        .enqueue(f.tenant, vec![healthy])
        .await
        .expect("enqueue");

    claim_one(&store, now()).await;
    let batch = store.claim(claim_at(now() + mins(1), 1)).await;
    let second = batch.expect("claim").jobs.remove(0);
    assert_eq!((second.id, second.attempt), (id, 2));

    // Both attempts are gone: it is given up, and does not stop the rest.
    let at = now() + mins(2);
    let batch = store.claim(claim_at(at, 5)).await.expect("claim");
    assert_eq!(ids(&batch.jobs), [healthy_id]);
    assert_eq!(ids(&batch.abandoned), [id]);
    let stored = store.stored_jobs(f.tenant).await;
    let failed = stored.iter().find(|job| job.id == id).expect("kept");
    assert_eq!(failed.attempts, 2);
    assert_eq!(failed.locked_until, None);
    assert_eq!(failed.failed_at, Some(at.as_second()));
    assert_eq!(failed.last_error.as_deref(), Some("lease_expired"));

    let late = store.complete(second.claim()).await;
    assert_eq!(late, Ok(Settlement::LeaseLost), "the record stays");
    let later = store.claim(claim_at(now() + mins(600), 5)).await;
    assert!(!ids(&later.expect("claim").jobs).contains(&id));
}

pub(super) async fn a_job_given_up_is_kept_and_never_claimed_again<S: Store>(store: S) {
    let f = fixture(&store, 0).await;
    store
        .enqueue(f.tenant, vec![job(now())])
        .await
        .expect("enqueue");
    let claimed = claim_one(&store, now()).await.claim();
    let failed = store.fail(claimed, now() + secs(3), BROKEN).await;
    assert_eq!(failed, Ok(Settlement::Applied));

    let stored = store.stored_jobs(f.tenant).await;
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].failed_at, Some((now() + secs(3)).as_second()));
    assert_eq!(stored[0].last_error.as_deref(), Some("address_refused"));
    let later = store.claim(claim_at(now() + mins(600), 5)).await;
    assert_eq!(later, Ok(tempro_core::ClaimedJobs::default()));
}

pub(super) async fn only_due_jobs_of_known_kinds_are_claimed_oldest_first<S: Store>(store: S) {
    let f = fixture(&store, 0).await;
    // Rounded up: a job never runs before its time.
    let future = job(now() + SignedDuration::from_nanos(1));
    let unknown = NewJob {
        kind: OTHER,
        ..job(now() - mins(9))
    };
    let (second, first) = (job(now()), job(now() - mins(1)));
    let mut tied = [job(now() - mins(2)), job(now() - mins(2))];
    tied.sort_by_key(|job| job.id);
    let expected = [tied[0].id, tied[1].id, first.id, second.id];
    let jobs = [vec![future, unknown.clone(), second, first], tied.to_vec()].concat();
    store.enqueue(f.tenant, jobs).await.expect("enqueue");

    let batch = store.claim(claim(3)).await.expect("claim");
    assert_eq!(ids(&batch.jobs), expected[..3], "the limit holds");
    let batch = store.claim(claim(10)).await.expect("claim");
    assert_eq!(ids(&batch.jobs), expected[3..]);
    let untouched = &store.stored_jobs(f.tenant).await[0];
    assert_eq!((untouched.id, untouched.attempts), (unknown.id, 0));

    // A version that knows it takes it. Without kinds there is nothing to do.
    let mut nothing = claim(10);
    nothing.kinds.clear();
    let none = store.claim(nothing).await;
    assert_eq!(none, Ok(tempro_core::ClaimedJobs::default()));
    let mut newer = claim(10);
    newer.kinds.push(OTHER);
    let batch = store.claim(newer).await.expect("claim");
    assert_eq!(ids(&batch.jobs), [unknown.id]);
}

pub(super) async fn concurrent_workers_take_each_job_once<S: Store>(store: S) {
    let tenants = [fixture(&store, 0).await, fixture(&store, 0).await];
    let mut expected = BTreeSet::new();
    for f in &tenants {
        let jobs: Vec<_> = (0..50).map(|_| job(now())).collect();
        expected.extend(jobs.iter().map(|job| job.id));
        store.enqueue(f.tenant, jobs).await.expect("enqueue");
    }
    let mut workers = Vec::new();
    for _ in 0..12 {
        let store = store.clone();
        workers.push(tokio::spawn(async move {
            let mut taken = Vec::new();
            loop {
                let batch = store.claim(claim(3)).await.expect("claim");
                if batch.jobs.is_empty() {
                    return taken;
                }
                for job in batch.jobs {
                    assert_eq!(job.attempt, 1);
                    let done = store.complete(job.claim()).await;
                    assert_eq!(done, Ok(Settlement::Applied));
                    taken.push(job.id);
                }
            }
        }));
    }
    let mut taken = Vec::new();
    for worker in workers {
        taken.extend(worker.await.expect("worker"));
    }
    // A worker stops early if the others hold every row at that moment.
    while let Some(job) = store.claim(claim(9)).await.expect("claim").jobs.pop() {
        taken.push(job.id);
    }
    assert_eq!(taken.len(), 100, "none twice");
    assert_eq!(taken.into_iter().collect::<BTreeSet<_>>(), expected);
}

pub(super) async fn a_refused_batch_stores_no_job<S: Store>(store: S) {
    let f = fixture(&store, 0).await;
    let twin = job(now());
    let repeated = vec![job(now()), twin.clone(), twin];
    let refused = store.enqueue(f.tenant, repeated).await;
    assert!(matches!(refused, Err(StorageError::Backend(_))));
    // Producers cannot build this one; the table refuses it as well.
    let text = NewJob {
        payload: JobPayload::from_stored("[]".to_owned()),
        ..job(now())
    };
    let refused = store.enqueue(f.tenant, vec![text]).await;
    assert!(matches!(refused, Err(StorageError::Backend(_))));
    assert!(store.stored_jobs(f.tenant).await.is_empty());

    let nobody = TenantId::new(Uuid::new_v4());
    let refused = store.enqueue(nobody, vec![job(now())]).await;
    assert_eq!(refused, Err(StorageError::NotFound));
}

pub(super) async fn the_longest_names_and_times_can_be_stored<S: Store>(store: S) {
    let f = fixture(&store, 0).await;
    let kind = JobKind::parse("k".repeat(tempro_core::MAX_JOB_NAME_LEN)).expect("kind");
    let new = NewJob {
        kind: kind.clone(),
        max_attempts: NonZeroU32::MAX,
        ..job(jiff::Timestamp::MAX)
    };
    store.enqueue(f.tenant, vec![new]).await.expect("enqueue");
    let mut request = claim_at(now(), 1);
    request.kinds = vec![kind];
    request.now = jiff::Timestamp::MAX;
    request.leased_until = jiff::Timestamp::MAX;
    let batch = store.claim(request).await.expect("claim");
    assert_eq!(batch.jobs[0].max_attempts, u32::MAX);
}
