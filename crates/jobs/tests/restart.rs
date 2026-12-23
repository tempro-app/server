//! A worker process killed in the middle of a job: the next one runs it.
//!
//! The process is this same test program, running only [`worker_process`], so
//! no handler for tests exists in the server.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

#[path = "../../storage/tests/support/mod.rs"]
mod support;

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use jiff::{SignedDuration, Timestamp};
use support::jobs::{GREET, JobProbe, job};
use support::{Store, fixture};
use tempro_core::{ClaimedJob, Clock, Entropy, EntropyError, JobQueue};
use tempro_jobs::{
    CALL_TIMEOUT, HandlerFuture, JobHandler, JobRegistry, Worker, WorkerOptions, WorkerSettings,
};
use tempro_storage::{ACQUIRE_TIMEOUT, BUSY_TIMEOUT, PostgresStore, SqliteStore};
use tokio::sync::Notify;

const DATABASE: &str = "TEMPRO_JOBS_TEST_DATABASE";
const JOURNAL: &str = "TEMPRO_JOBS_TEST_JOURNAL";
/// Set: the handler finishes. Unset: it starts and never ends.
const FINISH: &str = "TEMPRO_JOBS_TEST_FINISH";

/// Writes down what happens to each job, in a file that outlives the process.
struct Journal {
    file: PathBuf,
    finish: bool,
    finished: Arc<Notify>,
}

impl Journal {
    fn write(&self, event: &str, job: &ClaimedJob) {
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(&self.file)
            .expect("journal");
        writeln!(file, "{event} {} {}", job.id.as_uuid(), job.attempt).expect("write");
    }
}

impl JobHandler for Journal {
    fn handle<'a>(&'a self, job: &'a ClaimedJob) -> HandlerFuture<'a> {
        Box::pin(async move {
            self.write("started", job);
            if !self.finish {
                std::future::pending::<()>().await;
            }
            self.write("finished", job);
            self.finished.notify_one();
            Ok(())
        })
    }
}

/// The system clock, possibly after the lease of the killed process ended.
struct Later(SignedDuration);

impl Clock for Later {
    fn now(&self) -> Timestamp {
        Timestamp::now() + self.0
    }
}

struct Zeros;

impl Entropy for Zeros {
    fn random(&self) -> Result<[u8; 32], EntropyError> {
        Ok([0; 32])
    }
}

async fn work<Q: JobQueue + 'static>(queue: Q) {
    let finish = std::env::var_os(FINISH).is_some();
    let finished = Arc::new(Notify::new());
    let journal = Journal {
        file: std::env::var_os(JOURNAL).expect("journal").into(),
        finish,
        finished: Arc::clone(&finished),
    };
    let mut registry = JobRegistry::default();
    registry.register(GREET, Arc::new(journal)).expect("kind");
    let ahead = SignedDuration::from_hours(i64::from(finish));
    let settings = WorkerSettings::new(WorkerOptions::default()).expect("settings");
    Worker::new(
        queue,
        Arc::new(Later(ahead)),
        Arc::new(Zeros),
        registry,
        settings,
    )
    .run(async move { finished.notified().await })
    .await;
}

/// Not a test: the worker the tests below start as another process. Without
/// their variables it does nothing.
#[tokio::test]
async fn worker_process() {
    let Ok(url) = std::env::var(DATABASE) else {
        return;
    };
    if url.starts_with("sqlite:") {
        work(SqliteStore::connect(&url, 2).await.expect("connect")).await;
    } else {
        work(PostgresStore::connect(&url, 2).await.expect("connect")).await;
    }
}

/// A child that never outlives its test.
struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start(url: &str, journal: &Path, finish: bool) -> Process {
    let mut command = Command::new(std::env::current_exe().expect("this program"));
    command
        .args(["--exact", "worker_process"])
        .env(DATABASE, url)
        .env(JOURNAL, journal)
        .stdout(Stdio::null());
    if finish {
        command.env(FINISH, "1");
    }
    Process(command.spawn().expect("start"))
}

fn wait_for(what: &str, mut condition: impl FnMut() -> bool) {
    let started = Instant::now();
    while !condition() {
        assert!(started.elapsed() < Duration::from_mins(1), "no {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

async fn a_killed_process_loses_no_job<S: Store>(store: S, url: &str) {
    let tenant = fixture(&store, 0).await.tenant;
    let new = job(Timestamp::now());
    let id = new.id.as_uuid();
    store.enqueue(tenant, vec![new]).await.expect("enqueue");
    let journal = std::env::temp_dir().join(format!("tempro-jobs-{id}"));
    let lines = || std::fs::read_to_string(&journal).unwrap_or_default();

    let started = format!("started {id} 1\n");
    let mut first = start(url, &journal, false);
    wait_for("start", || lines() == started);
    // No signal, no cleanup: as when the machine loses power.
    first.0.kill().expect("kill");
    first.0.wait().expect("wait");
    let left = &JobProbe::stored_jobs(&store, tenant).await[0];
    assert_eq!(left.attempts, 1);
    assert!(
        left.locked_until.is_some(),
        "still held by the dead process"
    );

    let mut second = start(url, &journal, true);
    let mut ended = None;
    wait_for("end", || {
        ended = second.0.try_wait().expect("wait");
        ended.is_some()
    });
    let status = ended.expect("ended");
    assert!(status.success(), "{status}");
    assert_eq!(
        lines(),
        format!("{started}started {id} 2\nfinished {id} 2\n")
    );
    assert!(JobProbe::stored_jobs(&store, tenant).await.is_empty());
    let _ = std::fs::remove_file(journal);
}

#[tokio::test(flavor = "multi_thread")]
async fn on_sqlite() {
    let env = support::sqlite().await;
    // Forward slashes keep Windows drive paths valid inside the URL.
    let path = env.path.to_string_lossy().replace('\\', "/");
    a_killed_process_loses_no_job(env.store.clone(), &format!("sqlite://{path}")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn on_postgres() {
    let Some(env) = support::postgres().await else {
        return;
    };
    a_killed_process_loses_no_job(env.store.clone(), &env.app_url).await;
}

/// Otherwise the worker would give up calls that are only waiting their turn.
#[test]
fn a_call_may_wait_as_long_as_the_storage_does() {
    assert!(CALL_TIMEOUT > ACQUIRE_TIMEOUT + BUSY_TIMEOUT);
}
