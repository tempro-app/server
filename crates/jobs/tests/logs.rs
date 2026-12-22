//! What the worker logs: enough to follow a job, never what is in it.
//! A process of its own: `tracing` remembers per process who is interested in
//! an event, so tests running beside this one could silence it.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

mod support;

use std::io;
use std::sync::{Arc, Mutex};

use support::{FakeQueue, Fault, Handler, secs, start};
use tempro_core::{ClaimedJob, JobErrorCode};
use tempro_jobs::JobFailure;
use tokio::time::sleep;
use tracing_subscriber::fmt::MakeWriter;

const DOWN: JobErrorCode = JobErrorCode::new("smtp_unavailable");
const REFUSED: JobErrorCode = JobErrorCode::new("address_refused");

#[derive(Clone, Default)]
struct Logs(Arc<Mutex<Vec<u8>>>);

impl io::Write for Logs {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Logs {
    type Writer = Self;

    fn make_writer(&'a self) -> Self {
        self.clone()
    }
}

impl Logs {
    /// Captures what this thread logs while the guard lives.
    fn capture() -> (Self, tracing::subscriber::DefaultGuard) {
        let logs = Self::default();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .with_writer(logs.clone())
            .finish();
        (logs, tracing::subscriber::set_default(subscriber))
    }

    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).expect("text")
    }
}

/// What is logged about one job when the database fails with `fault` while
/// its result is stored.
async fn logs_of(max_attempts: u32, fault: impl Fn(&FakeQueue) + Send + Sync + 'static) -> String {
    let (logs, _guard) = Logs::capture();
    let queue = FakeQueue::default();
    queue.add(1, max_attempts);
    let handler = Handler::new({
        let queue = queue.clone();
        move |_| {
            fault(&queue);
            async { Ok(()) }
        }
    });
    let worker = start(&queue, &handler);
    sleep(secs(71)).await;
    worker.stop().await;
    logs.text()
}

#[tokio::test(start_paused = true)]
async fn logs_say_what_is_known_about_a_result() {
    let stolen = logs_of(3, FakeQueue::steal).await;
    let line = |text: &str, what: &str| {
        let found = text.lines().find(|line| line.contains(what));
        found
            .unwrap_or_else(|| panic!("no {what:?}: {text}"))
            .to_owned()
    };
    assert!(line(&stolen, "this attempt no longer holds the job").contains("WARN job{"));
    assert!(!stolen.contains("earlier call"), "{stolen}");

    // It was stored: saying that the job was lost would be false.
    let unanswered = logs_of(3, |queue| queue.set(Fault::AnswerLost)).await;
    line(&unanswered, "an earlier call stored the result, or");

    let down = |queue: &FakeQueue| queue.set(Fault::Down);
    let again = logs_of(3, down).await;
    line(&again, "unless it was stored, the job runs again");
    let given_up = logs_of(1, down).await;
    line(&given_up, "unless it was stored, the job is given up");
    assert!(!given_up.contains("runs again"), "{given_up}");

    let abandoned = logs_of(0, |_| ()).await;
    let abandoned = line(&abandoned, "job given up");
    assert!(abandoned.contains("lease_expired"), "{abandoned}");

    // A bug of the adapter ends the attempt, not in silence.
    let broken = logs_of(3, |queue| queue.set(Fault::Broken)).await;
    line(&broken, "an attempt panicked outside its handler");
    assert!(!broken.contains("secret"), "{broken}");
}

#[tokio::test(start_paused = true)]
async fn logs_identify_the_job_and_never_show_its_payload() {
    let (logs, _guard) = Logs::capture();

    let queue = FakeQueue::default();
    let ids = queue.add(4, 2);
    let [done, retried, refused, hangs] = ids[..] else {
        panic!("four jobs");
    };
    let handler = Handler::new(move |job: ClaimedJob| async move {
        tracing::info!("inside the handler");
        if job.id == done {
            Ok(())
        } else if job.id == retried {
            Err(JobFailure::Retry(DOWN))
        } else if job.id == refused {
            Err(JobFailure::Permanent(REFUSED))
        } else {
            assert_eq!(job.id, hangs);
            std::future::pending().await
        }
    });
    let worker = start(&queue, &handler);
    sleep(secs(300)).await;
    queue.set(Fault::Down);
    sleep(secs(10)).await;
    worker.stop().await;

    let text = logs.text();
    for id in ids {
        let id = id.as_uuid().to_string();
        let about = |line: &&str| line.contains(&id);
        assert!(
            text.lines().any(|line| about(&line)
                && line.contains("test.greet")
                && line.contains("attempt=1"))
        );
    }
    for code in ["smtp_unavailable", "address_refused", "timeout"] {
        assert!(text.contains(code), "{code}: {text}");
    }
    let inside = text
        .lines()
        .find(|line| line.contains("inside the handler"));
    assert!(inside.expect("logged").contains("attempt=1"), "{text}");
    assert!(text.contains("temporarily unavailable"), "{text}");
    assert!(!text.contains("secret"), "{text}");
}
