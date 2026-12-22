//! The worker over a queue in memory. Time is paused: it advances at once
//! when everybody waits, so nothing here depends on the speed of the machine.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

mod support;

use std::sync::Arc;
use std::sync::atomic::Ordering::SeqCst;

use support::{
    End, FakeQueue, Fault, GREET, Handler, NoEntropy, TestClock, Zeros, at, options, secs, start,
    start_with,
};
use tempro_core::{ClaimedJob, JobErrorCode};
use tempro_jobs::{
    JobFailure, JobRegistry, RegistryError, SettingsError, Worker, WorkerOptions, WorkerSettings,
};
use tokio::time::{sleep, timeout};

const DOWN: JobErrorCode = JobErrorCode::new("smtp_unavailable");
const REFUSED: JobErrorCode = JobErrorCode::new("address_refused");

#[tokio::test(start_paused = true)]
async fn jobs_are_done_as_soon_as_there_is_room() {
    let queue = FakeQueue::default();
    queue.add(5, 3);
    let handler = Handler::new(async |_| {
        sleep(secs(3)).await;
        Ok(())
    });
    let worker = start(&queue, &handler);
    // Three rounds of three seconds for five jobs, two at a time.
    sleep(secs(9) + secs(1)).await;
    assert_eq!(queue.ends(), vec![End::Done; 5]);
    assert_eq!(handler.most.load(SeqCst), 2, "the concurrency limit");
    // Only what fits is claimed: a job in a queue here would waste its lease.
    assert!(queue.claims().iter().all(|(_, limit)| *limit <= 2));
    worker.stop().await;
}

#[tokio::test(start_paused = true)]
async fn an_idle_worker_polls_at_its_interval() {
    let queue = FakeQueue::default();
    let handler = Handler::new(async |_| Ok(()));
    let worker = start(&queue, &handler);
    sleep(secs(5)).await;
    let polls: Vec<_> = queue.claims().into_iter().map(|(now, _)| now).collect();
    assert_eq!(polls, [at(0), at(2), at(4)]);
    // Something arrives and is noticed at the next poll.
    queue.add(1, 1);
    sleep(secs(2)).await;
    assert_eq!(queue.ends(), [End::Done]);
    worker.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_failed_job_is_retried_with_backoff_until_it_works() {
    let queue = FakeQueue::default();
    let ids = queue.add(1, 5);
    let expected = ids[0];
    let handler = Handler::new(move |job: ClaimedJob| async move {
        assert_eq!(job.id, expected, "the same id in every attempt");
        if job.attempt < 3 {
            return Err(JobFailure::Retry(DOWN));
        }
        Ok(())
    });
    let worker = start(&queue, &handler);
    sleep(secs(600)).await;
    let ends = queue.ends();
    let [End::Retry(first, one), End::Retry(second, two), End::Done] = &ends[..] else {
        panic!("{ends:?}");
    };
    assert_eq!((*first, *second), ("smtp_unavailable", "smtp_unavailable"));
    assert_eq!(*one, at(60));
    // It failed again when it ran, at 60 s, and then waits twice as long.
    assert_eq!(*two, at(60 + 120));
    worker.stop().await;
}

#[tokio::test(start_paused = true)]
async fn the_last_attempt_and_a_permanent_error_are_final() {
    let queue = FakeQueue::default();
    queue.add(1, 2);
    let handler = Handler::new(async |_| Err(JobFailure::Retry(DOWN)));
    let worker = start(&queue, &handler);
    sleep(secs(600)).await;
    let ends = queue.ends();
    assert_eq!(ends.len(), 2);
    assert_eq!(ends[1], End::Failed("smtp_unavailable"));
    worker.stop().await;

    let queue = FakeQueue::default();
    queue.add(1, 5);
    let handler = Handler::new(async |_| Err(JobFailure::Permanent(REFUSED)));
    let worker = start(&queue, &handler);
    sleep(secs(600)).await;
    assert_eq!(queue.ends(), [End::Failed("address_refused")]);
    worker.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_panic_is_a_retryable_failure_of_that_job_only() {
    let queue = FakeQueue::default();
    let ids = queue.add(2, 5);
    let broken = ids[0];
    let handler = Handler::new(move |job: ClaimedJob| async move {
        assert!(job.id != broken, "expected by this test");
        Ok(())
    });
    let worker = start(&queue, &handler);
    sleep(secs(1)).await;
    let ends = queue.ends();
    assert_eq!(ends.len(), 2);
    assert!(ends.contains(&End::Done));
    assert!(ends.contains(&End::Retry("panic", at(60))), "{ends:?}");
    worker.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_handler_that_takes_too_long_is_stopped_and_retried() {
    let queue = FakeQueue::default();
    queue.add(1, 5);
    let handler = Handler::new(async |_| std::future::pending().await);
    let worker = start(&queue, &handler);
    sleep(secs(9)).await;
    assert_eq!((handler.running(), queue.held()), (1, 1));
    sleep(secs(2)).await;
    assert_eq!(handler.running(), 0, "stopped, not forgotten");
    assert_eq!(queue.ends(), [End::Retry("timeout", at(10 + 60))]);
    worker.stop().await;
}

#[tokio::test(start_paused = true)]
async fn an_outage_is_waited_out() {
    let queue = FakeQueue::default();
    queue.add(1, 1);
    queue.set(Fault::Down);
    let handler = Handler::new(async |_| Ok(()));
    let worker = start(&queue, &handler);
    sleep(secs(100)).await;
    assert_eq!(handler.started.load(SeqCst), 0);
    queue.set(Fault::None);
    sleep(secs(7)).await;
    assert_eq!(queue.ends(), [End::Done]);
    // The pause after an error is not the poll interval: 0, 7, 14, ..., 105.
    assert_eq!(queue.claims()[0].0, at(105));
    worker.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_database_that_never_answers_does_not_stop_the_worker_forever() {
    let queue = FakeQueue::default();
    queue.add(1, 1);
    queue.set(Fault::Silent);
    let handler = Handler::new(async |_| Ok(()));
    let worker = start(&queue, &handler);
    sleep(secs(1)).await;
    queue.set(Fault::None);
    sleep(secs(60)).await;
    assert_eq!(queue.ends(), [End::Done]);
    worker.stop().await;
}

#[tokio::test(start_paused = true)]
async fn the_result_of_a_job_is_stored_after_a_short_outage() {
    let queue = FakeQueue::default();
    queue.add(1, 3);
    let handler = Handler::new({
        let queue = queue.clone();
        move |_| {
            queue.set(Fault::Down);
            async { Ok(()) }
        }
    });
    let worker = start(&queue, &handler);
    sleep(secs(1)).await;
    queue.set(Fault::None);
    sleep(secs(10)).await;
    assert_eq!(queue.ends(), [End::Done]);
    assert_eq!(handler.started.load(SeqCst), 1, "not done twice");
    worker.stop().await;
}

#[tokio::test(start_paused = true)]
async fn after_a_long_outage_the_job_runs_again() {
    let queue = FakeQueue::default();
    queue.add(1, 3);
    let handler = Handler::new({
        let queue = queue.clone();
        move |job: ClaimedJob| {
            if job.attempt == 1 {
                queue.set(Fault::Down);
            }
            async { Ok(()) }
        }
    });
    let worker = start(&queue, &handler);
    sleep(secs(80)).await;
    queue.set(Fault::None);
    sleep(secs(60)).await;
    assert_eq!(queue.ends(), [End::Done]);
    assert_eq!(handler.started.load(SeqCst), 2, "at least once");
    worker.stop().await;
}

/// A handler that succeeds after breaking the database with `fault`.
fn done_under(queue: &FakeQueue, fault: Fault) -> Arc<Handler> {
    let queue = queue.clone();
    Handler::new(move |_| {
        queue.set(fault);
        async { Ok(()) }
    })
}

#[tokio::test(start_paused = true)]
async fn a_result_whose_call_hangs_is_stored_by_the_next_one() {
    let queue = FakeQueue::default();
    queue.add(1, 3);
    let handler = done_under(&queue, Fault::RequestLost);
    let worker = start(&queue, &handler);
    // The limit of a call (25 s) and the pause (7 s).
    sleep(secs(31)).await;
    assert_eq!(queue.ends(), []);
    sleep(secs(2)).await;
    assert_eq!(queue.ends(), [End::Done]);
    sleep(secs(200)).await;
    assert_eq!(handler.started.load(SeqCst), 1, "not done twice");
    worker.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_result_stored_without_an_answer_counts_once() {
    let queue = FakeQueue::default();
    queue.add(1, 3);
    let handler = done_under(&queue, Fault::AnswerLost);
    let worker = start(&queue, &handler);
    sleep(secs(200)).await;
    assert_eq!(queue.ends(), [End::Done]);
    assert_eq!(handler.started.load(SeqCst), 1);
    worker.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_lost_lease_changes_nothing_and_frees_the_worker() {
    let queue = FakeQueue::default();
    queue.add(1, 3);
    let handler = Handler::new({
        let queue = queue.clone();
        move |_| {
            queue.steal();
            async { Ok(()) }
        }
    });
    let worker = start(&queue, &handler);
    sleep(secs(1)).await;
    assert_eq!((queue.ends().len(), queue.held()), (0, 1));
    assert_eq!(worker.stop().await, secs(0), "it does not insist");
}

#[tokio::test(start_paused = true)]
async fn abandoned_jobs_do_not_run_and_do_not_delay_the_others() {
    let queue = FakeQueue::default();
    // No attempt left, like jobs whose last one never reported back.
    queue.add(2, 0);
    queue.add(1, 3);
    let handler = Handler::new(async |_| Ok(()));
    let worker = start(&queue, &handler);
    // They filled the first batch, so the next claim follows at once.
    sleep(secs(1)).await;
    assert_eq!(queue.claims(), [(at(0), 2), (at(0), 2)]);
    assert_eq!(queue.ends(), [End::Done]);
    assert_eq!(handler.started.load(SeqCst), 1);
    worker.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_slow_claim_leaves_the_handler_less_time() {
    let queue = FakeQueue::default();
    queue.add(1, 5);
    queue.set(Fault::Slow);
    let handler = Handler::new({
        let queue = queue.clone();
        move |_| {
            queue.set(Fault::None);
            std::future::pending()
        }
    });
    let mut exact = options();
    exact.lease = secs(67);
    let worker = start_with(&queue, &handler, exact, Arc::new(Zeros));
    sleep(secs(20)).await;
    // Stopped 10 s after the claim began, not after it answered at 3 s.
    assert_eq!(queue.ends(), [End::Retry("timeout", at(10 + 60))]);
    worker.stop().await;
}

#[tokio::test(start_paused = true)]
async fn without_randomness_the_delay_has_no_jitter() {
    let queue = FakeQueue::default();
    queue.add(1, 5);
    let handler = Handler::new(async |_| Err(JobFailure::Retry(DOWN)));
    let worker = start_with(&queue, &handler, options(), Arc::new(NoEntropy));
    sleep(secs(1)).await;
    assert_eq!(queue.ends(), [End::Retry("smtp_unavailable", at(60))]);
    worker.stop().await;
}

#[tokio::test(start_paused = true)]
async fn stopping_waits_for_running_jobs_and_claims_nothing_else() {
    let queue = FakeQueue::default();
    queue.add(6, 3);
    let handler = Handler::new(async |_| {
        sleep(secs(3)).await;
        Ok(())
    });
    let worker = start(&queue, &handler);
    sleep(secs(1)).await;
    let claims = queue.claims().len();
    assert_eq!(worker.stop().await, secs(2), "what was left of the jobs");
    assert_eq!(queue.ends(), [End::Done, End::Done]);
    assert_eq!(queue.claims().len(), claims);
}

/// Dropping that claim could leave jobs held by nobody.
#[tokio::test(start_paused = true)]
async fn jobs_of_a_claim_in_progress_still_run_when_stopping() {
    let queue = FakeQueue::default();
    queue.add(3, 1);
    queue.set(Fault::Slow);
    let handler = Handler::new(async |_| Ok(()));
    let worker = start(&queue, &handler);
    sleep(secs(1)).await;
    queue.set(Fault::None);
    assert_eq!(worker.stop().await, secs(2));
    assert_eq!(queue.ends(), [End::Done, End::Done]);
    assert_eq!((queue.claims().len(), queue.held()), (1, 0));
}

#[tokio::test(start_paused = true)]
async fn stopping_gives_up_after_its_limit() {
    let queue = FakeQueue::default();
    queue.add(1, 3);
    let handler = Handler::new(async |_| std::future::pending().await);
    let worker = start(&queue, &handler);
    sleep(secs(1)).await;
    assert_eq!(worker.stop().await, secs(5));
    tokio::task::yield_now().await;
    assert_eq!(handler.running(), 0, "stopped");
    // Still held: another worker takes it when the lease ends.
    assert_eq!((queue.held(), queue.ends().len()), (1, 0));
}

#[tokio::test(start_paused = true)]
async fn stopping_is_bounded_even_if_the_database_never_answers() {
    let queue = FakeQueue::default();
    queue.set(Fault::Silent);
    let handler = Handler::new(async |_| Ok(()));
    let worker = start(&queue, &handler);
    sleep(secs(1)).await;
    assert_eq!(worker.stop().await, secs(5));
}

#[tokio::test(start_paused = true)]
async fn an_idle_worker_stops_at_once() {
    let queue = FakeQueue::default();
    let handler = Handler::new(async |_| Ok(()));
    let worker = start(&queue, &handler);
    sleep(secs(1)).await;
    assert_eq!(worker.stop().await, secs(0));
}

#[tokio::test(start_paused = true)]
async fn without_handlers_the_queue_is_never_read() {
    let queue = FakeQueue::default();
    queue.add(1, 1);
    let settings = WorkerSettings::new(options()).expect("settings");
    let registry = JobRegistry::default();
    let clock = Arc::new(TestClock::new());
    let worker = Worker::new(queue.clone(), clock, Arc::new(Zeros), registry, settings);
    timeout(secs(1), worker.run(std::future::pending()))
        .await
        .expect("returns at once");
    assert!(queue.claims().is_empty());
}

#[test]
fn a_kind_has_one_handler() {
    let handler = Handler::new(async |_| Ok(()));
    let mut registry = JobRegistry::default();
    assert!(registry.is_empty());
    registry
        .register(GREET, Arc::clone(&handler) as _)
        .expect("first");
    assert!(!registry.is_empty());
    let twice = registry.register(GREET, handler);
    assert_eq!(twice, Err(RegistryError::Duplicate(GREET)));
    assert_eq!(
        RegistryError::Duplicate(GREET).to_string(),
        "the job kind `test.greet` already has a handler"
    );
}

#[test]
fn settings_that_cannot_work_are_refused() {
    let invalid = |change: fn(&mut WorkerOptions)| {
        let mut options = options();
        change(&mut options);
        WorkerSettings::new(options)
            .map(|_| ())
            .expect_err("refused")
    };
    let zero = SettingsError::ZeroDuration;
    assert_eq!(invalid(|o| o.poll_interval = secs(0)), zero);
    assert_eq!(invalid(|o| o.handler_timeout = secs(0)), zero);
    assert_eq!(invalid(|o| o.storage_pause = secs(0)), zero);
    // The handler has to end, and its result be stored, within the lease.
    let short = SettingsError::LeaseTooShort;
    assert_eq!(invalid(|o| o.handler_timeout = o.lease), short);
    // Two calls of 25 s and the pause between them.
    assert_eq!(invalid(|o| o.lease = secs(66)), short);
    assert_eq!(
        invalid(|o| o.storage_pause = std::time::Duration::MAX),
        short
    );
    assert_eq!(
        invalid(|o| o.handler_timeout = std::time::Duration::MAX),
        short
    );
    let mut exact = options();
    exact.lease = secs(67);
    assert!(WorkerSettings::new(exact).is_ok());
    assert!(WorkerSettings::new(WorkerOptions::default()).is_ok());
}
