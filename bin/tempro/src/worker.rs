//! The `worker` role: runs the job queue beside the HTTP server and stops
//! with it.
//!
//! The first shutdown signal stops claiming at once, while the server still
//! drains. Running jobs may go on for as long as the server may take to shut
//! down (the drain delay plus the timeout), so the worker never makes a
//! shutdown longer. A second signal ends both immediately; when their lease
//! ends, the jobs that were running run again, or are given up if that was
//! their last attempt.

use std::io;
use std::sync::Arc;

use anyhow::Context as _;
use tempro_core::{BookingEmailStore, BusinessDirectory, JobQueue, OwnershipStore, SignInStore};
use tempro_jobs::{JobRegistry, RegistryError, Worker, WorkerOptions, WorkerSettings};
use tempro_notify::{BookingEmails, ForgetTransfers, OwnershipEmails, SignInEmails};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::mail::Mail;
use crate::serve::{ShutdownSettings, next_signal};
use crate::system::{SystemClock, SystemEntropy};

/// The handlers of this version: the emails, when there is a mail server, and
/// always the one that removes the addresses kept for some of them.
fn handlers<S>(store: S, mail: Option<Mail>) -> Result<JobRegistry, RegistryError>
where
    S: BookingEmailStore + BusinessDirectory + OwnershipStore + SignInStore + Clone + 'static,
{
    let mut registry = JobRegistry::default();
    let (clock, entropy) = (Arc::new(SystemClock), Arc::new(SystemEntropy));
    ForgetTransfers::new(store.clone(), clock.clone(), entropy.clone()).register(&mut registry)?;
    if let Some(Mail { sender, links }) = mail {
        SignInEmails::new(
            store.clone(),
            sender.clone(),
            clock.clone(),
            entropy.clone(),
        )
        .register(&mut registry)?;
        OwnershipEmails::new(store.clone(), sender.clone(), clock.clone())
            .register(&mut registry)?;
        BookingEmails::new(store, sender, links, clock, entropy).register(&mut registry)?;
    }
    Ok(registry)
}

fn options(shutdown: ShutdownSettings) -> WorkerOptions {
    WorkerOptions {
        shutdown_timeout: shutdown.drain_delay.saturating_add(shutdown.timeout),
        ..WorkerOptions::default()
    }
}

/// A worker over `queue` that respects the limits of the shutdown.
///
/// # Errors
/// Never with the options used here.
pub(crate) fn build<Q>(
    queue: Q,
    mail: Option<Mail>,
    shutdown: ShutdownSettings,
) -> anyhow::Result<Worker<Q>>
where
    Q: JobQueue
        + BookingEmailStore
        + BusinessDirectory
        + OwnershipStore
        + SignInStore
        + Clone
        + 'static,
{
    let settings = WorkerSettings::new(options(shutdown))?;
    let handlers = handlers(queue.clone(), mail)?;
    let (clock, entropy) = (Arc::new(SystemClock), Arc::new(SystemEntropy));
    Ok(Worker::new(queue, clock, entropy, handlers, settings))
}

/// Runs `server` and `worker` together. Both hear about every signal: the
/// worker, which stops when `stop` resolves, through this function, and the
/// server through `to_server`.
///
/// # Errors
/// The failure of the server, or a panic of the worker.
pub(crate) async fn run_beside<S, W>(
    server: S,
    to_server: mpsc::UnboundedSender<()>,
    mut signals: mpsc::UnboundedReceiver<()>,
    worker: impl FnOnce(oneshot::Receiver<()>) -> W,
) -> anyhow::Result<()>
where
    S: Future<Output = anyhow::Result<()>>,
    W: Future<Output = ()> + Send + 'static,
{
    let (stop, stopped) = oneshot::channel();
    let mut stop = Some(stop);
    let mut worker = Some(tokio::spawn(worker(stopped)));
    let mut received = 0_u32;
    tokio::pin!(server);
    let result = loop {
        tokio::select! {
            biased;
            () = next_signal(&mut signals) => {
                received += 1;
                // Either may have ended on its own already.
                if let Some(stop) = stop.take() {
                    let _ = stop.send(());
                }
                let _ = to_server.send(());
            }
            ended = finished(&mut worker) => {
                worker = None;
                ended?;
            }
            ended = &mut server => break ended,
        }
    };
    if let Some(mut worker) = worker {
        // Only a server that ended well after one signal leaves time.
        if result.is_err() || received != 1 {
            worker.abort();
            return result;
        }
        tokio::select! {
            biased;
            () = next_signal(&mut signals) => {
                worker.abort();
                tracing::warn!("second shutdown signal received; dropping running jobs");
            }
            ended = &mut worker => outcome(ended)?,
        }
    }
    result
}

/// Waits for the worker; never completes once there is none.
async fn finished(worker: &mut Option<JoinHandle<()>>) -> anyhow::Result<()> {
    match worker {
        Some(worker) => outcome(worker.await),
        None => std::future::pending().await,
    }
}

fn outcome(ended: Result<(), tokio::task::JoinError>) -> anyhow::Result<()> {
    ended.map_err(io::Error::from).context("job worker failed")
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    use std::time::Duration;

    use tokio::time::{Instant, sleep, timeout};

    use super::*;

    const LIMIT: Duration = Duration::from_secs(5);

    /// A server that stops when it hears a signal, as a drained one does.
    fn server() -> (
        impl Future<Output = anyhow::Result<()>>,
        mpsc::UnboundedSender<()>,
    ) {
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let server = async move {
            next_signal(&mut receiver).await;
            Ok(())
        };
        (server, sender)
    }

    #[derive(Default)]
    struct Dropped(Arc<AtomicBool>);

    impl Drop for Dropped {
        fn drop(&mut self) {
            self.0.store(true, SeqCst);
        }
    }

    #[test]
    fn the_worker_has_the_time_of_the_server() {
        let shutdown = ShutdownSettings {
            drain_delay: Duration::from_secs(3),
            timeout: Duration::from_secs(9),
        };
        assert_eq!(options(shutdown).shutdown_timeout, Duration::from_secs(12));
        assert!(WorkerSettings::new(options(shutdown)).is_ok());
    }

    #[tokio::test]
    async fn the_first_signal_stops_both_and_waits_for_running_jobs() {
        let (server, to_server) = server();
        let (trigger, signals) = mpsc::unbounded_channel();
        let ended = Arc::new(AtomicBool::new(false));
        let worker_ended = Arc::clone(&ended);
        trigger.send(()).expect("signal");
        let run = run_beside(server, to_server, signals, |stop| async move {
            stop.await.expect("told to stop");
            sleep(Duration::from_millis(100)).await;
            worker_ended.store(true, SeqCst);
        });
        timeout(LIMIT, run).await.expect("ends").expect("no error");
        assert!(ended.load(SeqCst), "the running job finished");
    }

    #[tokio::test]
    async fn a_second_signal_drops_running_jobs() {
        let (server, to_server) = server();
        let (trigger, signals) = mpsc::unbounded_channel();
        let dropped = Dropped::default();
        let was_dropped = Arc::clone(&dropped.0);
        let run = tokio::spawn(run_beside(server, to_server, signals, |_| async move {
            let _held = dropped;
            std::future::pending::<()>().await;
        }));
        trigger.send(()).expect("first");
        sleep(Duration::from_millis(100)).await;
        assert!(!run.is_finished(), "the worker is still busy");
        trigger.send(()).expect("second");
        let ended = timeout(LIMIT, run).await.expect("ends");
        ended.expect("no panic").expect("no error");
        let started = Instant::now();
        while !was_dropped.load(SeqCst) {
            assert!(started.elapsed() < LIMIT, "still running");
            sleep(Duration::from_millis(5)).await;
        }
    }

    #[tokio::test]
    async fn a_failure_of_the_server_does_not_wait_for_jobs() {
        let (to_server, _keep) = mpsc::unbounded_channel();
        let (_trigger, signals) = mpsc::unbounded_channel();
        let server = async { Err(anyhow::anyhow!("boom")) };
        let run = run_beside(server, to_server, signals, |_| std::future::pending());
        let failure = timeout(LIMIT, run).await.expect("ends");
        assert_eq!(failure.expect_err("reported").to_string(), "boom");
    }

    #[tokio::test]
    async fn the_server_goes_on_without_a_worker() {
        let (server, to_server) = server();
        let (trigger, signals) = mpsc::unbounded_channel();
        // The one of `tempro-jobs` does so when it has no handlers.
        let run = tokio::spawn(run_beside(server, to_server, signals, |_| async {}));
        sleep(Duration::from_millis(100)).await;
        assert!(!run.is_finished());
        trigger.send(()).expect("signal");
        let ended = timeout(LIMIT, run).await.expect("ends");
        ended.expect("no panic").expect("no error");
    }

    #[tokio::test]
    async fn a_worker_that_panics_is_not_ignored() {
        let (server, to_server) = server();
        let (_trigger, signals) = mpsc::unbounded_channel();
        let run = run_beside(server, to_server, signals, |_| async {
            panic!("expected by this test")
        });
        let failure = timeout(LIMIT, run).await.expect("ends");
        let failure = failure.expect_err("reported").to_string();
        assert_eq!(failure, "job worker failed");
    }

    /// Tests always unwind, so only the profile itself can tell. With `abort`
    /// one panicking handler would end the API too.
    #[test]
    fn the_released_binary_unwinds() {
        use figment::providers::{Format as _, Toml};
        let workspace = Toml::string(include_str!("../../../Cargo.toml"));
        let panic = figment::Figment::from(workspace).extract_inner("profile.release.panic");
        assert_eq!(panic, Ok("unwind".to_owned()));
    }
}
