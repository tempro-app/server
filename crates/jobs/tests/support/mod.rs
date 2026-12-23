//! A queue in memory, a clock that follows the paused time of the runtime,
//! and handlers made of closures.

#![allow(
    dead_code,
    unreachable_pub,
    clippy::expect_used,
    clippy::missing_panics_doc,
    clippy::unwrap_used
)]

use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use jiff::Timestamp;
use tempro_core::{
    ClaimRequest, ClaimedJob, ClaimedJobs, Clock, Entropy, EntropyError, JobClaim, JobErrorCode,
    JobId, JobKind, JobQueue, NewJob, RetryPolicy, Settlement, StorageError, StoredPayload,
    TenantId,
};
use tempro_jobs::{HandlerFuture, JobHandler, JobRegistry, Worker, WorkerOptions, WorkerSettings};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use uuid::Uuid;

pub const GREET: JobKind = JobKind::from_static("test.greet");

/// How a job ended, and when.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Done,
    Retry(&'static str, Timestamp),
    Failed(&'static str),
}

#[derive(Default)]
struct State {
    waiting: Vec<ClaimedJob>,
    held: Vec<(ClaimedJob, Timestamp)>,
    ends: Vec<End>,
    claims: Vec<(Timestamp, usize)>,
}

/// What is wrong with the database.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Fault {
    #[default]
    None,
    /// Every call fails.
    Down,
    /// Every call takes three seconds.
    Slow,
    /// Every call waits forever.
    Silent,
    /// The next call never reaches the database, and waits forever.
    RequestLost,
    /// The next result is stored, but the call waits forever.
    AnswerLost,
    /// The next call panics.
    Broken,
}

#[derive(Clone, Default)]
pub struct FakeQueue {
    state: Arc<Mutex<State>>,
    fault: Arc<Mutex<Fault>>,
}

impl FakeQueue {
    pub fn add(&self, count: usize, max_attempts: u32) -> Vec<JobId> {
        let jobs: Vec<_> = (0..count)
            .map(|_| ClaimedJob {
                id: JobId::new(Uuid::new_v4()),
                tenant: TenantId::new(Uuid::nil()),
                kind: GREET,
                payload: StoredPayload::new("{\"secret\":\"payload\"}".to_owned()),
                run_at: Timestamp::UNIX_EPOCH,
                attempt: 0,
                max_attempts,
            })
            .collect();
        let ids = jobs.iter().map(|job| job.id).collect();
        self.state.lock().unwrap().waiting.extend(jobs);
        ids
    }

    pub fn set(&self, fault: Fault) {
        *self.fault.lock().unwrap() = fault;
    }

    /// Fails, waits or goes on, according to the fault.
    async fn network(&self) -> Result<(), StorageError> {
        let fault = *self.fault.lock().unwrap();
        match fault {
            Fault::None | Fault::AnswerLost => Ok(()),
            Fault::Down => Err(StorageError::Unavailable("down".to_owned())),
            Fault::Slow => {
                tokio::time::sleep(secs(3)).await;
                Ok(())
            }
            Fault::Silent => std::future::pending().await,
            Fault::RequestLost => {
                self.set(Fault::None);
                std::future::pending().await
            }
            Fault::Broken => {
                self.set(Fault::None);
                panic!("secret of a panic")
            }
        }
    }

    /// Another worker takes the held jobs, as if their leases had ended.
    pub fn steal(&self) {
        for (job, _) in &mut self.state.lock().unwrap().held {
            job.attempt += 1;
        }
    }

    pub fn ends(&self) -> Vec<End> {
        self.state.lock().unwrap().ends.clone()
    }

    /// The instant and the limit of every claim that reached the database.
    pub fn claims(&self) -> Vec<(Timestamp, usize)> {
        self.state.lock().unwrap().claims.clone()
    }

    pub fn held(&self) -> usize {
        self.state.lock().unwrap().held.len()
    }

    async fn settle(&self, claim: JobClaim, end: End) -> Result<Settlement, StorageError> {
        self.network().await?;
        let settled = self.store(claim, end);
        if *self.fault.lock().unwrap() == Fault::AnswerLost {
            self.set(Fault::None);
            std::future::pending::<()>().await;
        }
        Ok(settled)
    }

    fn store(&self, claim: JobClaim, end: End) -> Settlement {
        let mut state = self.state.lock().unwrap();
        let found = state.held.iter().position(|(job, _)| job.claim() == claim);
        let Some(index) = found else {
            return Settlement::LeaseLost;
        };
        let (mut job, _) = state.held.remove(index);
        state.ends.push(end);
        if let End::Retry(_, run_at) = end {
            job.run_at = run_at;
            state.waiting.push(job);
        }
        Settlement::Applied
    }
}

impl JobQueue for FakeQueue {
    async fn enqueue(&self, _: TenantId, _: Vec<NewJob>) -> Result<(), StorageError> {
        unreachable!("workers do not enqueue")
    }

    async fn claim(&self, request: ClaimRequest) -> Result<ClaimedJobs, StorageError> {
        self.network().await?;
        let mut state = self.state.lock().unwrap();
        state.claims.push((request.now, request.limit.get()));
        let (expired, held): (Vec<_>, Vec<_>) = std::mem::take(&mut state.held)
            .into_iter()
            .partition(|(_, until)| *until <= request.now);
        state.held = held;
        state
            .waiting
            .extend(expired.into_iter().map(|(job, _)| job));
        let mut batch = ClaimedJobs::default();
        let waiting = std::mem::take(&mut state.waiting);
        for mut job in waiting {
            let full = batch.jobs.len() + batch.abandoned.len() == request.limit.get();
            if full || job.run_at > request.now || !request.kinds.contains(&job.kind) {
                state.waiting.push(job);
            } else if job.is_last_attempt() {
                batch.abandoned.push(job);
            } else {
                job.attempt += 1;
                state.held.push((job.clone(), request.leased_until));
                batch.jobs.push(job);
            }
        }
        Ok(batch)
    }

    async fn complete(&self, claim: JobClaim) -> Result<Settlement, StorageError> {
        self.settle(claim, End::Done).await
    }

    async fn retry(
        &self,
        claim: JobClaim,
        run_at: Timestamp,
        error: JobErrorCode,
    ) -> Result<Settlement, StorageError> {
        self.settle(claim, End::Retry(error.as_str(), run_at)).await
    }

    async fn fail(
        &self,
        claim: JobClaim,
        _: Timestamp,
        error: JobErrorCode,
    ) -> Result<Settlement, StorageError> {
        self.settle(claim, End::Failed(error.as_str())).await
    }
}

/// The Unix epoch plus the (paused) time since it was created.
pub struct TestClock(Instant);

impl TestClock {
    pub fn new() -> Self {
        Self(Instant::now())
    }
}

impl Clock for TestClock {
    fn now(&self) -> Timestamp {
        Timestamp::UNIX_EPOCH + self.0.elapsed()
    }
}

/// No jitter.
pub struct Zeros;

impl Entropy for Zeros {
    fn random(&self) -> Result<[u8; 32], EntropyError> {
        Ok([0; 32])
    }
}

/// A source that never works.
pub struct NoEntropy;

impl Entropy for NoEntropy {
    fn random(&self) -> Result<[u8; 32], EntropyError> {
        Err(EntropyError)
    }
}

type Script = dyn Fn(ClaimedJob) -> HandlerFuture<'static> + Send + Sync;

/// A handler made of a closure, which counts how many run at a time.
pub struct Handler {
    script: Box<Script>,
    pub started: AtomicUsize,
    running: Arc<AtomicUsize>,
    pub most: AtomicUsize,
}

struct InProgress(Arc<AtomicUsize>);

impl Drop for InProgress {
    fn drop(&mut self) {
        self.0.fetch_sub(1, SeqCst);
    }
}

impl Handler {
    pub fn new<F, R>(script: F) -> Arc<Self>
    where
        F: Fn(ClaimedJob) -> R + Send + Sync + 'static,
        R: Future<Output = Result<(), tempro_jobs::JobFailure>> + Send + 'static,
    {
        Arc::new(Self {
            script: Box::new(move |job| Box::pin(script(job))),
            started: AtomicUsize::new(0),
            running: Arc::default(),
            most: AtomicUsize::new(0),
        })
    }

    pub fn running(&self) -> usize {
        self.running.load(SeqCst)
    }
}

impl JobHandler for Handler {
    fn handle<'a>(&'a self, job: &'a ClaimedJob) -> HandlerFuture<'a> {
        Box::pin(async move {
            self.started.fetch_add(1, SeqCst);
            let now = self.running.fetch_add(1, SeqCst) + 1;
            let _running = InProgress(Arc::clone(&self.running));
            self.most.fetch_max(now, SeqCst);
            (self.script)(job.clone()).await
        })
    }
}

pub const fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

pub fn at(seconds: i64) -> Timestamp {
    Timestamp::from_second(seconds).expect("valid")
}

pub fn size(n: usize) -> NonZeroUsize {
    NonZeroUsize::new(n).expect("positive")
}

/// Polls every 2 s, two jobs at a time, 10 s each, leased for 70 s.
pub fn options() -> WorkerOptions {
    WorkerOptions {
        poll_interval: secs(2),
        concurrency: size(2),
        handler_timeout: secs(10),
        lease: secs(70),
        storage_pause: secs(7),
        shutdown_timeout: secs(5),
        retry: RetryPolicy::new(secs(60), secs(600)).expect("policy"),
    }
}

pub struct Running {
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

pub fn start(queue: &FakeQueue, handler: &Arc<Handler>) -> Running {
    start_with(queue, handler, options(), Arc::new(Zeros))
}

pub fn start_with(
    queue: &FakeQueue,
    handler: &Arc<Handler>,
    options: WorkerOptions,
    entropy: Arc<dyn Entropy>,
) -> Running {
    let mut registry = JobRegistry::default();
    registry
        .register(GREET, Arc::clone(handler) as _)
        .expect("register");
    let settings = WorkerSettings::new(options).expect("settings");
    let clock = Arc::new(TestClock::new());
    let worker = Worker::new(queue.clone(), clock, entropy, registry, settings);
    let (stop, stopped) = oneshot::channel();
    let task = tokio::spawn(worker.run(async move {
        let _ = stopped.await;
    }));
    Running { stop, task }
}

impl Running {
    /// Stops the worker and returns how long it took.
    pub async fn stop(self) -> Duration {
        let started = Instant::now();
        self.stop.send(()).expect("still running");
        self.task.await.expect("the worker never panics");
        started.elapsed()
    }
}
