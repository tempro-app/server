//! The loop that claims jobs and the life of one attempt.

use std::fmt;
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::Duration;

use jiff::Timestamp;
use tempro_core::{
    ClaimRequest, ClaimedJob, Clock, Entropy, JobErrorCode, JobQueue, Settlement, StorageError,
};
use tokio::sync::oneshot;
use tokio::task::JoinSet;
use tokio::time::{Instant, sleep, sleep_until, timeout, timeout_at};
use tracing::Instrument as _;

use crate::handler::{JobFailure, JobHandler, JobRegistry};
use crate::settings::{LEASE_MARGIN, WorkerOptions, WorkerSettings};

/// The attempt took longer than the time limit.
pub const TIMEOUT: JobErrorCode = JobErrorCode::new("timeout");
/// The handler panicked.
pub const PANIC: JobErrorCode = JobErrorCode::new("panic");

/// How long a claim may take. Longer than the storage waits for a connection
/// or a lock: it only ends calls that a silent network would keep forever.
const CLAIM_TIMEOUT: Duration = Duration::from_secs(30);

/// Runs the jobs of a queue.
pub struct Worker<Q> {
    shared: Arc<Shared<Q>>,
}

struct Shared<Q> {
    queue: Q,
    clock: Arc<dyn Clock>,
    entropy: Arc<dyn Entropy>,
    registry: JobRegistry,
    options: WorkerOptions,
}

impl<Q> fmt::Debug for Worker<Q> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Worker")
            .field("registry", &self.shared.registry)
            .field("options", &self.shared.options)
            .finish_non_exhaustive()
    }
}

impl<Q: JobQueue + 'static> Worker<Q> {
    /// A worker that runs the handlers of `registry`.
    #[must_use]
    pub fn new(
        queue: Q,
        clock: Arc<dyn Clock>,
        entropy: Arc<dyn Entropy>,
        registry: JobRegistry,
        settings: WorkerSettings,
    ) -> Self {
        Self {
            shared: Arc::new(Shared {
                queue,
                clock,
                entropy,
                registry,
                options: *settings.get(),
            }),
        }
    }

    /// Works until `stop` completes. From then on nothing else is claimed
    /// and running jobs have the shutdown timeout to finish; the rest are
    /// dropped and run again, here or elsewhere, when their lease ends.
    ///
    /// Without handlers it returns at once and never reads the queue. No
    /// failure of a job or of the storage ends it.
    pub async fn run(self, stop: impl Future<Output = ()> + Send) {
        if self.shared.registry.is_empty() {
            tracing::info!("no job handlers registered: the job queue is not polled");
            return;
        }
        let (stopping, stopped) = oneshot::channel();
        let limit = self.shared.options.shutdown_timeout;
        let give_up = async {
            stop.await;
            // Nobody listens once the work ended.
            let _ = stopping.send(());
            sleep(limit).await;
        };
        tokio::select! {
            biased;
            () = self.work(stopped) => tracing::info!("job worker stopped"),
            // Dropping the work also stops the handlers.
            () = give_up => tracing::warn!(
                timeout = ?limit,
                "job worker stopped before its jobs ended; they run again when their lease ends"
            ),
        }
    }

    /// Claims and runs jobs until told to stop, then waits for those running.
    async fn work(&self, mut stopped: oneshot::Receiver<()>) {
        let kinds: Vec<_> = self.shared.registry.kinds();
        tracing::info!(?kinds, "job worker started");
        let mut running = JoinSet::new();
        let mut next_poll = Instant::now();
        loop {
            while running.try_join_next().is_some() {}
            let free = self.shared.options.concurrency.get() - running.len();
            tokio::select! {
                biased;
                _ = &mut stopped => break,
                Some(_) = running.join_next() => {}
                () = sleep_until(next_poll), if free > 0 => {
                    // Not interrupted by a stop: the jobs it takes would be
                    // held by nobody until their lease ends.
                    if let Some(free) = NonZeroUsize::new(free) {
                        next_poll = self.poll(&mut running, free).await;
                    }
                }
            }
        }
        while running.join_next().await.is_some() {}
    }

    /// Claims up to `free` jobs and starts them. Returns when to look again.
    async fn poll(&self, running: &mut JoinSet<()>, free: NonZeroUsize) -> Instant {
        let shared = &self.shared;
        let options = &shared.options;
        // Before the claim, so the lease never seems longer than it is.
        let claimed_at = Instant::now();
        let now = shared.clock.now();
        let request = ClaimRequest {
            kinds: shared.registry.kinds(),
            limit: free,
            now,
            leased_until: now.checked_add(options.lease).unwrap_or(Timestamp::MAX),
        };
        let claim = timeout(CLAIM_TIMEOUT, shared.queue.claim(request)).await;
        let batch = match claim.unwrap_or_else(|_| Err(no_answer())) {
            Ok(batch) => batch,
            Err(error) => {
                tracing::error!(%error, "cannot claim jobs");
                return Instant::now() + options.storage_pause;
            }
        };
        for job in &batch.abandoned {
            tracing::error!(
                job = %job.id.as_uuid(), kind = %job.kind, attempt = job.attempt,
                error = %JobErrorCode::LEASE_EXPIRED, "job given up"
            );
        }
        let found = batch.jobs.len() + batch.abandoned.len();
        for job in batch.jobs {
            // The queue only returns the kinds it was asked for.
            if let Some(handler) = shared.registry.get(&job.kind) {
                running.spawn(Arc::clone(shared).attempt(handler, job, claimed_at));
            }
        }
        if found < free.get() {
            Instant::now() + options.poll_interval
        } else {
            // There may be more.
            Instant::now()
        }
    }
}

fn no_answer() -> StorageError {
    StorageError::Unavailable("no answer in time".to_owned())
}

/// What is left to store about an attempt.
#[derive(Clone, Copy)]
enum Verdict {
    Done,
    Retry(Timestamp, JobErrorCode),
    GiveUp(JobErrorCode),
}

impl<Q: JobQueue + 'static> Shared<Q> {
    /// One attempt, from the claim to its stored result.
    async fn attempt(
        self: Arc<Self>,
        handler: Arc<dyn JobHandler>,
        job: ClaimedJob,
        claimed_at: Instant,
    ) {
        let span = tracing::info_span!(
            "job", id = %job.id.as_uuid(), kind = %job.kind, attempt = job.attempt
        );
        let lease_end = claimed_at + self.options.lease;
        // A slow claim used up part of the lease.
        let deadline =
            (Instant::now() + self.options.handler_timeout).min(lease_end - LEASE_MARGIN);
        async {
            let result = run(handler, job.clone(), deadline).await;
            let verdict = self.judge(&job, result);
            let settling = self.settle(&job, verdict);
            if timeout_at(lease_end, settling).await.is_err() {
                tracing::error!("cannot store the result of the job; it runs again");
            }
        }
        .instrument(span)
        .await;
    }

    fn judge(&self, job: &ClaimedJob, result: Result<(), JobFailure>) -> Verdict {
        match result {
            Ok(()) => Verdict::Done,
            Err(JobFailure::Retry(code)) if !job.is_last_attempt() => {
                let now = self.clock.now();
                let next = self.options.retry.next_run(now, job.attempt, self.jitter());
                Verdict::Retry(next, code)
            }
            Err(JobFailure::Retry(code) | JobFailure::Permanent(code)) => Verdict::GiveUp(code),
        }
    }

    /// Zero, the longest delay, when there is no randomness.
    fn jitter(&self) -> u64 {
        let bytes = self.entropy.random().unwrap_or_default();
        bytes
            .first_chunk()
            .map_or(0, |bytes| u64::from_le_bytes(*bytes))
    }

    /// Stores the result, insisting while the storage fails: the work is done
    /// and would be repeated otherwise. The caller limits how long.
    async fn settle(&self, job: &ClaimedJob, verdict: Verdict) {
        let claim = job.claim();
        loop {
            let settled = match verdict {
                Verdict::Done => self.queue.complete(claim).await,
                Verdict::Retry(at, code) => self.queue.retry(claim, at, code).await,
                Verdict::GiveUp(code) => self.queue.fail(claim, self.clock.now(), code).await,
            };
            match settled {
                Ok(Settlement::Applied) => return report(verdict),
                // Also after an unknown outcome that was stored after all.
                Ok(Settlement::LeaseLost) => {
                    return tracing::warn!("this attempt no longer holds the job");
                }
                Err(error) => tracing::error!(%error, "cannot store the result of the job yet"),
            }
            sleep(self.options.storage_pause).await;
        }
    }
}

fn report(verdict: Verdict) {
    match verdict {
        Verdict::Done => tracing::info!("job done"),
        Verdict::Retry(at, error) => tracing::warn!(%error, next_run = %at, "job failed; retrying"),
        Verdict::GiveUp(error) => tracing::error!(%error, "job given up"),
    }
}

/// Runs the handler in a task of its own, which contains a panic. Dropping
/// the set stops the task, at the deadline and when the worker is dropped.
async fn run(
    handler: Arc<dyn JobHandler>,
    job: ClaimedJob,
    deadline: Instant,
) -> Result<(), JobFailure> {
    let mut task = JoinSet::new();
    task.spawn(async move { handler.handle(&job).await }.in_current_span());
    match timeout_at(deadline, task.join_next()).await {
        Ok(Some(Ok(result))) => result,
        Ok(_) => Err(JobFailure::Retry(PANIC)),
        Err(_) => Err(JobFailure::Retry(TIMEOUT)),
    }
}
