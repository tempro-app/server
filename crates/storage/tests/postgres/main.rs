//! PostgreSQL specifics: the `EXCLUDE` guard, row-level security as the
//! non-owner application role, savepoints, bounded block retries and the
//! configuration lock. Skipped without `TEMPRO_TEST_POSTGRES_URL`.

#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::type_complexity,
    clippy::unwrap_used
)]

#[path = "../support/mod.rs"]
mod support;

/// Skips the test when no PostgreSQL server is configured.
macro_rules! require_pg {
    () => {
        match postgres().await {
            Some(env) => env,
            None => return,
        }
    };
}

mod days_off;
mod emails;
mod isolation;
mod jobs;
mod network;
mod panel;
mod team;

use std::time::Duration;

use sqlx::postgres::PgQueryResult;
use sqlx::{Connection, PgConnection};
use support::business::{business, configuration, professional};
use support::{Fixture, PostgresEnv, Probe, at, fixture, postgres};
use tempro_core::{
    AgendaReader, BlockId, BlockRequest, BlockStore, BookingStore, BusinessConfigStore,
    ConfigurationChange, ConfigurationStore, Rejection, StaffRegistry, StorageError, StorageHealth,
};
use uuid::Uuid;

fn secs(h: i8, m: i8) -> i64 {
    at(h, m).as_second()
}

/// Inserts an agenda row through `conn` (any role, any tenant GUC).
async fn insert_entry(
    conn: &mut PgConnection,
    tenant: Uuid,
    staff: Uuid,
    kind: &str,
    (start, service_end, blocked_until): (i64, Option<i64>, i64),
    status: &str,
) -> Result<PgQueryResult, sqlx::Error> {
    let booking = (kind == "appointment").then(Uuid::new_v4);
    sqlx::query(
        "INSERT INTO agenda_entries \
         (id, tenant_id, staff_id, kind, booking_id, start_at, service_end, blocked_until, status) \
         VALUES ($1, $2, $3, $4, $5, to_timestamp($6::bigint), to_timestamp($7::bigint), \
                 to_timestamp($8::bigint), $9)",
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
    .execute(conn)
    .await
}

fn code(error: &sqlx::Error) -> String {
    error
        .as_database_error()
        .and_then(sqlx::error::DatabaseError::code)
        .map(std::borrow::Cow::into_owned)
        .unwrap_or_default()
}

async fn admin_conn(env: &PostgresEnv) -> PgConnection {
    PgConnection::connect(&env.admin_url).await.expect("admin")
}

async fn app_conn(env: &PostgresEnv) -> PgConnection {
    PgConnection::connect(&env.app_url).await.expect("app")
}

async fn set_tenant(conn: &mut PgConnection, tenant: Uuid) {
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(conn)
        .await
        .expect("tenant");
}

// ------------------------------------------------------- the EXCLUDE guard

#[tokio::test]
async fn the_exclusion_constraint_rejects_overlaps_whatever_the_grid() {
    let env = require_pg!();
    let f = fixture(&env.store, 2).await;
    let (tenant, staff) = (f.tenant.as_uuid(), f.id(0).as_uuid());
    let mut conn = admin_conn(&env).await;
    let appointment = |start: (i8, i8), end: (i8, i8), until: (i8, i8)| {
        (
            secs(start.0, start.1),
            Some(secs(end.0, end.1)),
            secs(until.0, until.1),
        )
    };
    insert_entry(
        &mut conn,
        tenant,
        staff,
        "appointment",
        appointment((9, 15), (9, 45), (9, 45)),
        "active",
    )
    .await
    .expect("first");
    // 09:20 on another grid, a contained range, a block and a covering range.
    for (kind, range) in [
        ("appointment", appointment((9, 20), (9, 50), (9, 50))),
        ("appointment", appointment((9, 30), (9, 35), (9, 40))),
        ("block", (secs(9, 0), None, secs(9, 16))),
        ("block", (secs(8, 0), None, secs(18, 0))),
    ] {
        let error = insert_entry(&mut conn, tenant, staff, kind, range, "active")
            .await
            .expect_err("overlap");
        assert_eq!(code(&error), "23P01", "{kind}: {error}");
    }
    // Adjacent ranges, another professional, cancelled rows and another
    // tenant never conflict.
    insert_entry(
        &mut conn,
        tenant,
        staff,
        "appointment",
        appointment((9, 45), (10, 0), (10, 0)),
        "active",
    )
    .await
    .expect("adjacent after");
    insert_entry(
        &mut conn,
        tenant,
        staff,
        "appointment",
        appointment((9, 0), (9, 15), (9, 15)),
        "active",
    )
    .await
    .expect("adjacent before");
    insert_entry(
        &mut conn,
        tenant,
        f.id(1).as_uuid(),
        "appointment",
        appointment((9, 20), (9, 50), (9, 50)),
        "active",
    )
    .await
    .expect("other staff");
    insert_entry(
        &mut conn,
        tenant,
        staff,
        "appointment",
        appointment((9, 20), (9, 50), (9, 50)),
        "cancelled",
    )
    .await
    .expect("cancelled");
}

#[tokio::test]
async fn schema_constraints_reject_malformed_rows() {
    let env = require_pg!();
    let f = fixture(&env.store, 1).await;
    let other = fixture(&env.store, 1).await;
    let (tenant, staff) = (f.tenant.as_uuid(), f.id(0).as_uuid());
    let mut conn = admin_conn(&env).await;
    let cases: [(&str, Uuid, Uuid, &str, (i64, Option<i64>, i64), &str, &str); 8] = [
        (
            "empty range",
            tenant,
            staff,
            "block",
            (secs(9, 0), None, secs(9, 0)),
            "active",
            "23514",
        ),
        (
            "inverted range",
            tenant,
            staff,
            "block",
            (secs(9, 0), None, secs(8, 0)),
            "active",
            "23514",
        ),
        (
            "unknown status",
            tenant,
            staff,
            "block",
            (secs(9, 0), None, secs(10, 0)),
            "gone",
            "23514",
        ),
        (
            "unknown kind",
            tenant,
            staff,
            "break",
            (secs(9, 0), None, secs(10, 0)),
            "active",
            "23514",
        ),
        (
            "appointment without service_end",
            tenant,
            staff,
            "appointment",
            (secs(9, 0), None, secs(10, 0)),
            "active",
            "23514",
        ),
        (
            "blocked_until before service_end",
            tenant,
            staff,
            "appointment",
            (secs(9, 0), Some(secs(9, 30)), secs(9, 20)),
            "active",
            "23514",
        ),
        (
            "block with a service_end",
            tenant,
            staff,
            "block",
            (secs(9, 0), Some(secs(9, 30)), secs(9, 30)),
            "active",
            "23514",
        ),
        (
            "staff of another tenant",
            other.tenant.as_uuid(),
            staff,
            "block",
            (secs(9, 0), None, secs(10, 0)),
            "active",
            "23503",
        ),
    ];
    for (name, tenant, staff, kind, range, status, expected) in cases {
        let error = insert_entry(&mut conn, tenant, staff, kind, range, status)
            .await
            .expect_err(name);
        assert_eq!(code(&error), expected, "{name}: {error}");
    }
    let nulls = sqlx::query("INSERT INTO agenda_entries (id, tenant_id, staff_id, kind, start_at, blocked_until) VALUES ($1, $2, $3, 'block', now(), NULL)")
        .bind(Uuid::new_v4())
        .bind(tenant)
        .bind(staff)
        .execute(&mut conn)
        .await
        .expect_err("NOT NULL");
    assert_eq!(code(&nulls), "23502");
}

#[tokio::test]
async fn the_agenda_query_is_served_by_the_exclusion_index() {
    let env = require_pg!();
    let f = fixture(&env.store, 1).await;
    env.store.book(f.book(at(9, 0), &[0])).await.expect("book");
    let mut conn = admin_conn(&env).await;
    let mut tx = conn.begin().await.expect("tx");
    sqlx::query("SET LOCAL enable_seqscan = off")
        .execute(&mut *tx)
        .await
        .expect("set");
    let plan: Vec<String> = sqlx::query_scalar(
        "EXPLAIN SELECT id FROM agenda_entries \
         WHERE tenant_id = $1 AND staff_id = $2 AND status = 'active' \
           AND tstzrange(start_at, blocked_until, '[)') \
               && tstzrange(to_timestamp($3::bigint), to_timestamp($4::bigint), '[)')",
    )
    .bind(f.tenant.as_uuid())
    .bind(f.id(0).as_uuid())
    .bind(secs(0, 0))
    .bind(secs(23, 0))
    .fetch_all(&mut *tx)
    .await
    .expect("plan");
    assert!(
        plan.iter()
            .any(|line| line.contains("agenda_entries_no_overlap")),
        "{plan:#?}"
    );
}

// ---------------------------------------------- guard races inside commands

/// An uncommitted row inserted behind the engine's back (foreign key triggers
/// off, so it takes no staff lock): the command's own insert has to wait for
/// it and then loses to the exclusion constraint.
async fn uncommitted_row(
    env: &PostgresEnv,
    f: &Fixture,
    kind: &str,
    range: (i64, Option<i64>, i64),
) -> sqlx::Transaction<'static, sqlx::Postgres> {
    let mut tx = env.admin.begin().await.expect("tx");
    sqlx::query("SET LOCAL session_replication_role = replica")
        .execute(&mut *tx)
        .await
        .expect("replica");
    insert_entry(
        &mut tx,
        f.tenant.as_uuid(),
        f.id(0).as_uuid(),
        kind,
        range,
        "active",
    )
    .await
    .expect("uncommitted row");
    tx
}

#[tokio::test]
async fn any_professional_rolls_back_to_the_savepoint_after_23p01_and_tries_the_next() {
    let env = require_pg!();
    let f = fixture(&env.store, 2).await;
    let rival = uncommitted_row(
        &env,
        &f,
        "appointment",
        (secs(9, 0), Some(secs(9, 30)), secs(9, 30)),
    )
    .await;

    let store = env.store.clone();
    let request = f.book(at(9, 0), &[0, 1]);
    let booking = tokio::spawn(async move { store.book(request).await });
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(!booking.is_finished(), "the insert waits for the rival");
    rival.commit().await.expect("commit rival");

    // 23P01 on the first candidate, SAVEPOINT rollback, second candidate.
    let outcome = booking.await.expect("task").expect("second candidate");
    assert_eq!(outcome.appointment.staff, f.id(1));
    assert_eq!(env.store.count_entries(f.tenant).await, 2);
}

#[tokio::test]
async fn a_single_candidate_losing_the_guard_race_is_slot_taken() {
    let env = require_pg!();
    let f = fixture(&env.store, 1).await;
    let rival = uncommitted_row(
        &env,
        &f,
        "appointment",
        (secs(9, 15), Some(secs(9, 45)), secs(9, 45)),
    )
    .await;
    let store = env.store.clone();
    let request = f.book(at(9, 0), &[0]);
    let booking = tokio::spawn(async move { store.book(request).await });
    tokio::time::sleep(Duration::from_millis(400)).await;
    rival.commit().await.expect("commit rival");
    assert_eq!(
        booking.await.expect("task").expect_err("lost the race"),
        StorageError::Rejected(Rejection::Taken)
    );
}

fn block_request(f: &Fixture, from: (i8, i8), to: (i8, i8)) -> BlockRequest {
    BlockRequest {
        tenant: f.tenant,
        staff: f.id(0),
        block: BlockId::new(Uuid::new_v4()),
        range: support::range(at(from.0, from.1), at(to.0, to.1)),
    }
}

#[tokio::test]
async fn a_block_merge_that_loses_a_race_retries_and_merges() {
    let env = require_pg!();
    let f = fixture(&env.store, 1).await;
    let rival = uncommitted_row(&env, &f, "block", (secs(12, 0), None, secs(13, 0))).await;
    let store = env.store.clone();
    let request = block_request(&f, (12, 30), (14, 0));
    let merging = tokio::spawn(async move { store.create_block(request).await });
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(!merging.is_finished(), "the insert waits for the rival");
    rival.commit().await.expect("commit rival");

    // 23P01 on the first attempt; the retry sees and merges the rival.
    let outcome = merging.await.expect("task").expect("merged after a retry");
    assert_eq!(outcome.merged.len(), 1);
    assert_eq!(outcome.range, support::range(at(12, 0), at(14, 0)));
    let loaded = env
        .store
        .load_agenda(f.tenant, f.id(0), Fixture::window())
        .await
        .expect("agenda");
    assert_eq!(loaded.blocks, [outcome.range]);
}

#[tokio::test]
async fn block_merge_retries_are_bounded() {
    let env = require_pg!();
    let f = fixture(&env.store, 1).await;
    let rival = uncommitted_row(&env, &f, "block", (secs(12, 0), None, secs(13, 0))).await;
    let store = env.store.clone().with_block_attempts(1);
    let request = block_request(&f, (12, 30), (14, 0));
    let merging = tokio::spawn(async move { store.create_block(request).await });
    tokio::time::sleep(Duration::from_millis(400)).await;
    rival.commit().await.expect("commit rival");
    assert_eq!(
        merging.await.expect("task").expect_err("gave up"),
        StorageError::Contention { attempts: 1 }
    );
    // Nothing of the failed attempt remains.
    let loaded = env
        .store
        .load_agenda(f.tenant, f.id(0), Fixture::window())
        .await
        .expect("agenda");
    assert_eq!(loaded.blocks, [support::range(at(12, 0), at(13, 0))]);
}

#[tokio::test]
async fn a_race_with_an_appointment_fails_immediately_with_the_conflicts() {
    let env = require_pg!();
    let f = fixture(&env.store, 1).await;
    let rival = uncommitted_row(
        &env,
        &f,
        "appointment",
        (secs(12, 0), Some(secs(12, 30)), secs(12, 30)),
    )
    .await;
    let store = env.store.clone();
    let request = block_request(&f, (11, 0), (13, 0));
    let blocking = tokio::spawn(async move { store.create_block(request).await });
    tokio::time::sleep(Duration::from_millis(400)).await;
    rival.commit().await.expect("commit rival");

    // The retry finds the appointment and reports it: not a retry loop.
    let error = blocking.await.expect("task").expect_err("conflict");
    let StorageError::BlockConflict(conflicts) = error else {
        panic!("expected the conflicting appointments, got {error:?}");
    };
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].appointment.start(), at(12, 0));
}

// ------------------------------------------------------ configuration lock

#[tokio::test]
async fn a_configuration_change_in_flight_makes_the_booking_wait_and_fail_as_stale() {
    let env = require_pg!();
    let f = fixture(&env.store, 1).await;
    // A configuration change: locks the staff row and bumps its version.
    let mut change = env.admin.begin().await.expect("tx");
    sqlx::query("UPDATE staff SET config_version = config_version + 1 WHERE id = $1")
        .bind(f.id(0).as_uuid())
        .execute(&mut *change)
        .await
        .expect("bump");

    let store = env.store.clone();
    let request = f.book(at(9, 0), &[0]); // validated against version 0
    let booking = tokio::spawn(async move { store.book(request).await });
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(!booking.is_finished(), "the booking waits for the change");
    change.commit().await.expect("commit change");

    assert_eq!(
        booking.await.expect("task").expect_err("stale"),
        StorageError::StaleConfiguration {
            expected: 0,
            current: 1
        }
    );
    assert_eq!(
        env.store
            .config_version(f.tenant, f.id(0))
            .await
            .expect("version"),
        1
    );
}

/// Without the configuration lock the second writer finishes while the first,
/// which did not see its change, is still going to commit: the first would
/// change a service without bumping a professional who now performs it.
#[tokio::test]
async fn configuration_writers_take_turns() {
    let env = require_pg!();
    let b = business(&env.store, 1).await;
    let (tenant, service) = (b.fixture.tenant, b.service.clone());
    let added = support::add_staff(&env.store, tenant).await.staff;
    // Stops the first writer at the only professional it knows of.
    let mut gate = env.admin.begin().await.expect("tx");
    sqlx::query("SELECT 1 FROM staff WHERE id = $1 FOR UPDATE")
        .bind(b.fixture.id(0).as_uuid())
        .execute(&mut *gate)
        .await
        .expect("lock");

    let (store, id) = (env.store.clone(), service.id);
    let first = tokio::spawn(async move { store.save_service(tenant, service).await });
    tokio::time::sleep(Duration::from_millis(400)).await;
    let store = env.store.clone();
    let member = professional(added, "Luis", &[id]);
    let second = tokio::spawn(async move { store.save_professional(tenant, member).await });
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(!first.is_finished(), "the first writer is stopped");
    assert!(!second.is_finished(), "the second writer waits its turn");

    gate.commit().await.expect("release");
    assert_eq!(first.await.expect("task"), Ok(()));
    assert_eq!(second.await.expect("task"), Ok(()));
}

/// Waiting for longer would keep the configuration lock, and with it every
/// other change, for as long as somebody else holds the row.
#[tokio::test]
async fn a_change_from_the_panel_gives_up_on_a_stuck_professional() {
    let env = require_pg!();
    let b = business(&env.store, 2).await;
    let tenant = b.fixture.tenant;
    let before = configuration(&env.store, tenant).await;
    let mut stuck = env.admin.begin().await.expect("tx");
    sqlx::query("SELECT 1 FROM staff WHERE id = $1 FOR UPDATE")
        .bind(b.fixture.id(0).as_uuid())
        .execute(&mut *stuck)
        .await
        .expect("lock");

    let hours = ConfigurationChange::ReplaceHours(support::weekly(10, 12));
    let changing = env
        .store
        .change_configuration(tenant, before.version, hours);
    let ended = tokio::time::timeout(Duration::from_secs(15), changing).await;
    let refused = ended.expect("it gives up").expect_err("stuck");
    assert!(matches!(refused, StorageError::Unavailable(_)), "{refused}");
    // The versions of the business and of the professionals are part of it.
    assert_eq!(configuration(&env.store, tenant).await, before);
}

#[tokio::test]
async fn a_lost_server_fails_the_ping_and_running_commands_as_unavailable() {
    let env = require_pg!();
    let f = fixture(&env.store, 1).await;
    assert_eq!(env.store.ping().await, Ok(()));
    let mut gate = env.admin.begin().await.expect("tx");
    sqlx::query("SELECT 1 FROM staff WHERE id = $1 FOR UPDATE")
        .bind(f.id(0).as_uuid())
        .execute(&mut *gate)
        .await
        .expect("lock");
    let (store, request) = (env.store.clone(), f.book(at(9, 0), &[0]));
    let booking = tokio::spawn(async move { store.book(request).await });
    tokio::time::sleep(Duration::from_millis(400)).await;

    // The server drops every connection of the application and takes no more.
    // PostgreSQL only allows that from another database.
    let (server, name) = env.admin_url.rsplit_once('/').expect("database");
    let mut server = PgConnection::connect(&format!("{server}/postgres"))
        .await
        .expect("server");
    for statement in [
        format!("ALTER DATABASE {name} ALLOW_CONNECTIONS false"),
        format!(
            "SELECT pg_terminate_backend(pid) FROM pg_stat_activity \
             WHERE usename = 'tempro_app' AND datname = '{name}'"
        ),
    ] {
        let statement = sqlx::query(sqlx::AssertSqlSafe(statement));
        statement.execute(&mut server).await.expect("disconnect");
    }
    let lost = booking.await.expect("task").expect_err("lost");
    assert!(matches!(lost, StorageError::Unavailable(_)), "{lost:?}");
    assert!(env.store.ping().await.is_err());
}
