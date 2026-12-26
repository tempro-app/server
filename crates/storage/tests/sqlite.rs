//! SQLite specifics: connection setup, constraints, the index behind the
//! agenda query and the single-writer flow.

#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::type_complexity,
    clippy::unwrap_used
)]

mod support;

use std::io::Write as _;
use std::time::Duration;

use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode};
use sqlx::{Connection, Executor, Row, SqliteConnection};
use support::jobs::{claim, job};
use support::panel;
use support::{Fixture, at, fixture, mins, now, sqlite};
use tempro_core::{
    BookingStore, JobQueue, MemberStore, Role, SignInStore, StaffRegistry, StorageError,
    StorageHealth, TenantId,
};
use tempro_storage::{BUSY_TIMEOUT, SqliteStore};
use uuid::Uuid;

fn secs(h: i8, m: i8) -> i64 {
    at(h, m).as_second()
}

async fn insert_entry(
    pool: &sqlx::SqlitePool,
    tenant: Uuid,
    staff: Uuid,
    kind: &str,
    (start, service_end, blocked_until): (i64, Option<i64>, i64),
    status: &str,
) -> Result<sqlx::sqlite::SqliteQueryResult, sqlx::Error> {
    let booking = (kind == "appointment").then(Uuid::new_v4);
    sqlx::query(
        "INSERT INTO agenda_entries \
         (id, tenant_id, staff_id, kind, booking_id, start_at, service_end, blocked_until, status) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )
    .bind(Uuid::new_v4())
    .bind(tenant)
    .bind(staff)
    .bind(kind)
    .bind(booking)
    .bind(start)
    .bind(service_end)
    .bind(blocked_until)
    .bind(status)
    .execute(pool)
    .await
}

#[tokio::test]
async fn every_connection_has_foreign_keys_on_and_a_busy_timeout() {
    let env = sqlite().await;
    let pool = env.store.pool();
    // Hold all ten pooled connections at once so each one is inspected.
    let mut held = Vec::new();
    for _ in 0..10 {
        held.push(pool.acquire().await.expect("connection"));
    }
    assert_eq!(held.len(), 10);
    for conn in &mut held {
        let foreign_keys: i64 = sqlx::query_scalar("PRAGMA foreign_keys")
            .fetch_one(&mut **conn)
            .await
            .expect("pragma");
        assert_eq!(foreign_keys, 1);
        let busy: i64 = sqlx::query_scalar("PRAGMA busy_timeout")
            .fetch_one(&mut **conn)
            .await
            .expect("pragma");
        assert_eq!(busy, i64::try_from(BUSY_TIMEOUT.as_millis()).expect("fits"));
        let journal: String = sqlx::query_scalar("PRAGMA journal_mode")
            .fetch_one(&mut **conn)
            .await
            .expect("pragma");
        assert_eq!(journal, "wal");
    }
}

#[tokio::test]
async fn options_that_turn_foreign_keys_off_are_overridden() {
    let dir = std::env::temp_dir().join(format!("tempro-sqlite-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).expect("dir");
    let options = SqliteConnectOptions::new()
        .filename(dir.join("a.db"))
        .foreign_keys(false)
        .busy_timeout(Duration::from_millis(1));
    let store = SqliteStore::connect_with(options, 2)
        .await
        .expect("connect");
    let on: i64 = sqlx::query_scalar("PRAGMA foreign_keys")
        .fetch_one(store.pool())
        .await
        .expect("pragma");
    assert_eq!(on, 1);
    drop(store);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn an_invalid_url_is_a_backend_error_without_echoing_it() {
    let error = SqliteStore::connect("mysql://user:secret@host/db", 1)
        .await
        .expect_err("invalid");
    assert!(matches!(error, StorageError::Backend(_)));
    assert!(!error.to_string().contains("secret"), "{error}");
}

#[tokio::test]
async fn a_write_lock_held_too_long_is_unavailable() {
    let env = sqlite().await;
    let mut writer = env.store.pool().acquire().await.expect("connection");
    writer.execute("BEGIN IMMEDIATE").await.expect("lock");
    let options = SqliteConnectOptions::new().filename(&env.path);
    let store = SqliteStore::connect_with(options, 1)
        .await
        .expect("connect");
    let impatient = store.pool().execute("PRAGMA busy_timeout = 1").await;
    impatient.expect("pragma");
    let error = store
        .create_tenant(TenantId::new(Uuid::new_v4()))
        .await
        .expect_err("busy");
    assert!(matches!(error, StorageError::Unavailable(_)), "{error:?}");
}

#[tokio::test]
async fn the_ping_reads_the_file_and_needs_no_lock() {
    let env = sqlite().await;
    let pool = env.store.pool();
    // Everything in the file itself, nothing in the write-ahead log.
    let checkpoint = pool.execute("PRAGMA wal_checkpoint(TRUNCATE)").await;
    checkpoint.expect("checkpoint");
    let mut writer = pool.acquire().await.expect("connection");
    writer.execute("BEGIN IMMEDIATE").await.expect("lock");
    assert_eq!(env.store.ping().await, Ok(()));

    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .open(&env.path)
        .expect("file");
    file.write_all(&[0xff; 100]).expect("damage the header");
    assert!(env.store.ping().await.is_err(), "not a database any more");
}

#[tokio::test]
async fn opening_waits_for_a_lock_longer_than_a_request() {
    let env = sqlite().await;
    env.store.close().await;
    // Out of WAL mode, so opening it needs the lock of this writer.
    let options = SqliteConnectOptions::new().filename(&env.path);
    let plain = options.clone().journal_mode(SqliteJournalMode::Delete);
    let mut other = SqliteConnection::connect_with(&plain).await.expect("open");
    other.execute("BEGIN EXCLUSIVE").await.expect("lock");
    let opening = tokio::spawn(SqliteStore::connect_with(options, 2));
    tokio::time::sleep(Duration::from_secs(6)).await;
    other.execute("COMMIT").await.expect("release");
    let store = opening.await.expect("task").expect("opened");
    store.close().await;
}

#[tokio::test]
async fn schema_constraints_reject_malformed_rows() {
    let env = sqlite().await;
    let f = fixture(&env.store, 1).await;
    let other = fixture(&env.store, 1).await;
    let pool = env.store.pool();
    let (tenant, staff) = (f.tenant.as_uuid(), f.id(0).as_uuid());
    let cases: [(&str, Uuid, Uuid, &str, (i64, Option<i64>, i64), &str); 8] = [
        (
            "empty range",
            tenant,
            staff,
            "block",
            (secs(9, 0), None, secs(9, 0)),
            "active",
        ),
        (
            "inverted range",
            tenant,
            staff,
            "block",
            (secs(9, 0), None, secs(8, 0)),
            "active",
        ),
        (
            "unknown status",
            tenant,
            staff,
            "block",
            (secs(9, 0), None, secs(10, 0)),
            "gone",
        ),
        (
            "unknown kind",
            tenant,
            staff,
            "break",
            (secs(9, 0), None, secs(10, 0)),
            "active",
        ),
        (
            "appointment without service_end",
            tenant,
            staff,
            "appointment",
            (secs(9, 0), None, secs(10, 0)),
            "active",
        ),
        (
            "blocked_until before service_end",
            tenant,
            staff,
            "appointment",
            (secs(9, 0), Some(secs(9, 30)), secs(9, 20)),
            "active",
        ),
        (
            "block with a service_end",
            tenant,
            staff,
            "block",
            (secs(9, 0), Some(secs(9, 30)), secs(9, 30)),
            "active",
        ),
        // Foreign keys are enforced: the staff member belongs to another tenant.
        (
            "staff of another tenant",
            other.tenant.as_uuid(),
            staff,
            "block",
            (secs(9, 0), None, secs(10, 0)),
            "active",
        ),
    ];
    for (name, tenant, staff, kind, range, status) in cases {
        let result = insert_entry(pool, tenant, staff, kind, range, status).await;
        assert!(result.is_err(), "{name} must be rejected");
    }
    let unknown_staff = insert_entry(
        pool,
        tenant,
        Uuid::new_v4(),
        "block",
        (secs(9, 0), None, secs(10, 0)),
        "active",
    )
    .await
    .expect_err("foreign key");
    assert!(
        unknown_staff
            .as_database_error()
            .is_some_and(sqlx::error::DatabaseError::is_foreign_key_violation),
        "{unknown_staff}"
    );
    let nulls = sqlx::query(
        "INSERT INTO agenda_entries (id, tenant_id, staff_id, kind, start_at, blocked_until) \
         VALUES (?1, ?2, ?3, 'block', 1, NULL)",
    )
    .bind(Uuid::new_v4())
    .bind(tenant)
    .bind(staff)
    .execute(pool)
    .await;
    assert!(nulls.is_err(), "NOT NULL");
}

#[tokio::test]
async fn the_agenda_query_uses_the_composite_index() {
    let env = sqlite().await;
    let plan: Vec<String> = sqlx::query(
        "EXPLAIN QUERY PLAN SELECT id FROM agenda_entries \
         WHERE tenant_id = ?1 AND staff_id = ?2 AND status = 'active' \
           AND start_at < ?4 AND blocked_until > ?3 ORDER BY start_at",
    )
    .bind(Uuid::new_v4())
    .bind(Uuid::new_v4())
    .bind(secs(0, 0))
    .bind(secs(23, 0))
    .fetch_all(env.store.pool())
    .await
    .expect("plan")
    .iter()
    .map(|row| row.get::<String, _>("detail"))
    .collect();
    assert!(
        plan.iter()
            .any(|line| line.contains("agenda_entries_staff_time_idx")),
        "{plan:#?}"
    );
}

#[tokio::test]
async fn writes_wait_for_the_single_writer_instead_of_failing() {
    let env = sqlite().await;
    let f = fixture(&env.store, 1).await;
    // Another connection holds the write lock (BEGIN IMMEDIATE).
    let mut writer = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&env.path)
            .busy_timeout(BUSY_TIMEOUT),
    )
    .await
    .expect("writer");
    writer.execute("BEGIN IMMEDIATE").await.expect("lock");

    let store = env.store.clone();
    let request = f.book(at(9, 0), &[0]);
    let booking = tokio::spawn(async move { store.book(request).await });
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        !booking.is_finished(),
        "the write waits on the busy timeout"
    );
    writer.execute("COMMIT").await.expect("release");
    booking.await.expect("task").expect("booked after the wait");
    assert_eq!(support::appointments(&env.store, &f, 0).await.len(), 1);
}

#[tokio::test]
async fn reads_do_not_wait_for_the_writer() {
    let env = sqlite().await;
    let f = fixture(&env.store, 1).await;
    let mut writer =
        SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&env.path))
            .await
            .expect("writer");
    writer.execute("BEGIN IMMEDIATE").await.expect("lock");
    let loaded = tokio::time::timeout(
        Duration::from_secs(5),
        tempro_core::AgendaReader::load_agenda(&env.store, f.tenant, f.id(0), Fixture::window()),
    )
    .await
    .expect("not blocked")
    .expect("agenda");
    assert!(loaded.appointments.is_empty());
    writer.execute("ROLLBACK").await.expect("release");
}

// ------------------------------------------------------------ the job queue

#[tokio::test]
async fn an_idle_poll_does_not_need_the_write_lock() {
    let env = sqlite().await;
    let f = fixture(&env.store, 0).await;
    let later = job(now() + mins(1));
    env.store
        .enqueue(f.tenant, vec![later])
        .await
        .expect("enqueue");
    let mut writer = env.store.pool().acquire().await.expect("connection");
    writer.execute("BEGIN IMMEDIATE").await.expect("write lock");

    let polling = env.store.claim(claim(5));
    let idle = tokio::time::timeout(Duration::from_secs(5), polling)
        .await
        .expect("does not wait for the writer")
        .expect("claim");
    assert!(idle.jobs.is_empty());

    writer.execute("ROLLBACK").await.expect("release");
}

/// Producers cannot build such a job; the table refuses it as well.
#[tokio::test]
async fn a_payload_that_is_no_object_is_refused() {
    let env = sqlite().await;
    let tenant = fixture(&env.store, 0).await.tenant.as_uuid();
    for (payload, accepted) in [("{}", true), ("[]", false)] {
        let insert = "INSERT INTO jobs (id, tenant_id, kind, payload, run_at, max_attempts) \
                      VALUES (?1, ?2, 'test.greet', ?3, 1, 1)";
        let done = sqlx::query(insert)
            .bind(job(now()).id.as_uuid())
            .bind(tenant)
            .bind(payload)
            .execute(env.store.pool())
            .await;
        assert_eq!(done.is_ok(), accepted, "{payload}: {done:?}");
    }
}

#[tokio::test]
async fn the_index_serves_the_claim_query() {
    let env = sqlite().await;
    let explain = format!("EXPLAIN QUERY PLAN {}", tempro_storage::SQLITE_CLAIM);
    let plan: Vec<String> = sqlx::query(sqlx::AssertSqlSafe(explain))
        .bind("[\"test.greet\"]")
        .bind(1_i64)
        .bind(2_i64)
        .bind("lease_expired")
        .bind(5_i64)
        .fetch_all(env.store.pool())
        .await
        .expect("plan")
        .iter()
        .map(|row| row.get::<String, _>("detail"))
        .collect();
    let plan = plan.join("\n");
    assert!(plan.contains("jobs_due_idx (run_at<?)"), "{plan}");
    assert!(!plan.contains("TEMP B-TREE"), "{plan}");
}

#[tokio::test]
async fn a_session_works_when_its_last_use_cannot_be_stored() {
    let env = sqlite().await;
    let tenant = support::business::business(&env.store, 1)
        .await
        .fixture
        .tenant;
    let owner = panel::member(tenant, panel::OWNER, Role::Owner);
    env.store.add_member(owner).await.expect("owner");
    panel::sign_in(&env.store, 1, tenant, panel::OWNER, now()).await;
    sqlx::query(
        "CREATE TRIGGER refuse BEFORE UPDATE ON panel_sessions \
         BEGIN SELECT RAISE(ABORT, 'refused'); END",
    )
    .execute(env.store.pool())
    .await
    .expect("trigger");
    let later = now() + panel::hours(2);
    let found = env.store.find_session(panel::session(1), later).await;
    assert!(found.expect("session").is_some());
}

/// The days are text here, compared as such: only one spelling is stored.
#[tokio::test]
async fn a_day_off_is_stored_only_as_a_range_of_dates_with_a_short_reason() {
    let env = sqlite().await;
    let (a, b) = (fixture(&env.store, 1).await, fixture(&env.store, 1).await);
    let (own, theirs) = (a.id(0).as_uuid(), b.id(0).as_uuid());
    let (monday, long) = ("2030-03-04", "x".repeat(201));
    for (staff, first, last, reason, accepted) in [
        (own, monday, monday, None, true),
        (own, monday, "2030-03-05", Some("x"), true),
        (own, "2030-03-05", monday, None, false),
        (own, monday, monday, Some(""), false),
        (own, monday, monday, Some(&*long), false),
        (own, monday, "2030-3-5", None, false),
        (own, "2030-02-30", monday, None, false),
        (own, monday, "today", None, false),
        (theirs, monday, monday, None, false),
    ] {
        let stored = sqlx::query(
            "INSERT INTO days_off (tenant_id, id, staff_id, first_day, last_day, reason) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )
        .bind(a.tenant.as_uuid())
        .bind(Uuid::new_v4())
        .bind(staff)
        .bind(first)
        .bind(last)
        .bind(reason)
        .execute(env.store.pool())
        .await;
        assert_eq!(stored.is_ok(), accepted, "{first} {last} {stored:?}");
    }
}

/// The same cases as on PostgreSQL.
#[tokio::test]
async fn a_transfer_is_stored_only_as_a_whole_offer_or_a_whole_transfer() {
    let env = sqlite().await;
    let tenant = fixture(&env.store, 0).await.tenant.as_uuid();
    let offer = "randomblob(16), randomblob(16), 1, 2";
    let none = "NULL, NULL, NULL, NULL";
    let emails = "'a@b.example', 'c@d.example'";
    for (kind, of_offer, completed, addresses, accepted) in [
        ("admin", offer, "NULL", "NULL, NULL", true),
        ("admin", offer, "NULL", "NULL, NULL", false),
        ("leaves", none, "3", emails, true),
        ("leaves", none, "3", emails, true),
        ("stays", none, "3", emails, false),
        ("admin", none, "NULL", "NULL, NULL", false),
        ("admin", none, "3", "NULL, NULL", false),
        ("admin", none, "3", "'a@b.example', NULL", false),
        ("admin", offer, "3", emails, false),
    ] {
        let sql = format!(
            "INSERT INTO ownership_transfers (tenant_id, id, previous_owner, owner_id, \
             recipient_id, requested_at, expires_at, completed_at, previous_email, new_email) \
             VALUES (?1, randomblob(16), '{kind}', {of_offer}, {completed}, {addresses})"
        );
        let stored = sqlx::query(sqlx::AssertSqlSafe(sql.clone()))
            .bind(tenant)
            .execute(env.store.pool())
            .await;
        assert_eq!(stored.is_ok(), accepted, "{sql} {stored:?}");
    }
    // Without the offer in the way, these are refused for what they are.
    let delete = "DELETE FROM ownership_transfers";
    let deleted = sqlx::query(delete).execute(env.store.pool()).await;
    deleted.expect(delete);
    for (of_offer, addresses) in [
        (offer, emails),
        ("randomblob(16), NULL, 1, 2", "NULL, NULL"),
        ("randomblob(4), randomblob(16), 1, 2", "NULL, NULL"),
    ] {
        let sql = format!(
            "INSERT INTO ownership_transfers (tenant_id, id, previous_owner, owner_id, \
             recipient_id, requested_at, expires_at, previous_email, new_email) \
             VALUES (?1, randomblob(16), 'admin', {of_offer}, {addresses})"
        );
        let stored = sqlx::query(sqlx::AssertSqlSafe(sql.clone()))
            .bind(tenant)
            .execute(env.store.pool())
            .await;
        assert!(stored.is_err(), "{sql}");
    }
}
