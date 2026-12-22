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

#[tokio::test(start_paused = true)]
async fn logs_identify_the_job_and_never_show_its_payload() {
    let logs = Logs::default();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(logs.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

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

    let text = String::from_utf8(logs.0.lock().unwrap().clone()).expect("text");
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
