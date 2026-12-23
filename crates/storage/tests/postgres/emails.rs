//! A stuck lock: whoever serves the job queue waits a limited time for it, so
//! jobs cannot hold the connections that requests need.

use std::time::{Duration, Instant};

use sqlx::{Postgres, Transaction};
use tempro_core::{
    BookingEmail, BookingEmailStore as _, EmailDecision, EmailRequest, JobId, JobQueue as _,
    Settlement, StorageError,
};
use uuid::Uuid;

use super::postgres;
use super::support::business::{Configured, business, token};
use super::support::jobs::{claim, job};
use super::support::{PostgresEnv, at, fixture, now};

/// Well below the 25 s a call of the worker may take.
const LIMIT: Duration = Duration::from_secs(20);

/// Locks a row until the transaction ends.
async fn hold(env: &PostgresEnv, table: &str, id: Uuid) -> Transaction<'static, Postgres> {
    let mut tx = env.admin.begin().await.expect("tx");
    let sql = format!("SELECT 1 FROM {table} WHERE id = $1 FOR UPDATE");
    let locked = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .execute(&mut *tx)
        .await
        .expect("lock");
    assert_eq!(locked.rows_affected(), 1);
    tx
}

/// The setting ends with the transaction: a request that gets the connection
/// next waits as long as before.
async fn assert_no_limit_left(env: &PostgresEnv) {
    let mut held = Vec::new();
    for _ in 0..env.store.pool().size() {
        let mut conn = env.store.pool().acquire().await.expect("connection");
        let limit: String = sqlx::query_scalar("SHOW lock_timeout")
            .fetch_one(&mut *conn)
            .await
            .expect("setting");
        assert_eq!(limit, "0");
        held.push(conn);
    }
}

fn confirmation(b: &Configured, booking: tempro_core::BookingId) -> EmailRequest {
    EmailRequest {
        tenant: b.fixture.tenant,
        booking,
        email: BookingEmail::Confirmation,
        job: JobId::new(Uuid::new_v4()),
        now: now(),
        next: JobId::new(Uuid::new_v4()),
        token: Some(token(Uuid::new_v4().as_u128()).hash()),
    }
}

#[tokio::test]
async fn the_worker_gives_up_on_a_job_locked_by_somebody_else() {
    let env = require_pg!();
    let tenant = fixture(&env.store, 0).await.tenant;
    let stuck = job(now());
    let id = stuck.id;
    env.store.enqueue(tenant, vec![stuck]).await.expect("ok");
    let claimed = env.store.claim(claim(1)).await.expect("claim").jobs;
    let held = claimed[0].claim();

    let lock = hold(&env, "jobs", id.as_uuid()).await;
    let started = Instant::now();
    let waited = tokio::time::timeout(LIMIT, env.store.complete(held));
    let error = waited.await.expect("a limited wait").expect_err("locked");
    assert!(matches!(error, StorageError::Unavailable(_)), "{error:?}");
    assert!(started.elapsed() > Duration::from_secs(5), "it does wait");
    assert_no_limit_left(&env).await;

    lock.rollback().await.expect("release");
    let done = env.store.complete(held).await;
    assert_eq!(done, Ok(Settlement::Applied));
}

#[tokio::test]
async fn an_email_gives_up_on_a_booking_locked_by_somebody_else() {
    let env = require_pg!();
    let b = business(&env.store, 1).await;
    let booked = b.book_for(&env.store, "+34600111222", at(9, 0), &[0]).await;
    let booked = booked.appointment;
    let request = confirmation(&b, booked.booking);

    let lock = hold(&env, "agenda_entries", booked.id.as_uuid()).await;
    let waited = tokio::time::timeout(LIMIT, env.store.prepare_email(request));
    let error = waited.await.expect("a limited wait").expect_err("locked");
    assert!(matches!(error, StorageError::Unavailable(_)), "{error:?}");
    assert_no_limit_left(&env).await;

    lock.rollback().await.expect("release");
    let sent = env.store.prepare_email(request).await.expect("free");
    assert!(matches!(sent, EmailDecision::Send(_)));
}

/// The decision is about the booking once it is locked, not about what was
/// there when the email began to wait.
#[tokio::test]
async fn an_email_sees_the_change_it_waited_for() {
    let env = require_pg!();
    let b = business(&env.store, 1).await;
    let booked = b.book_for(&env.store, "+34600111222", at(9, 0), &[0]).await;
    let booked = booked.appointment;
    let mut change = env.admin.begin().await.expect("tx");
    sqlx::query("UPDATE agenda_entries SET status = 'cancelled' WHERE id = $1")
        .bind(booked.id.as_uuid())
        .execute(&mut *change)
        .await
        .expect("cancel");
    let (store, request) = (env.store.clone(), confirmation(&b, booked.booking));
    let waiting = tokio::spawn(async move { store.prepare_email(request).await });
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(!waiting.is_finished(), "it waits for the change");
    change.commit().await.expect("commit");
    let decision = waiting.await.expect("task");
    let cancelled = tempro_core::EmailSkip::Cancelled;
    assert_eq!(decision, Ok(EmailDecision::Skip(cancelled)));
}
