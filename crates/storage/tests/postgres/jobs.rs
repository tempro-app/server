//! Who sees the job queue: a tenant its own jobs, the worker all of them,
//! anybody else none.

use sqlx::{Connection as _, PgConnection};
use tempro_core::{JobQueue as _, NewJob, Settlement, TenantId};

use super::support::jobs::{claim, job};
use super::support::{PostgresEnv, fixture, now};
use super::{app_conn, code, postgres, set_tenant};

async fn set_worker(conn: &mut PgConnection, value: &str) {
    sqlx::query("SELECT set_config('app.job_worker', $1, true)")
        .bind(value)
        .execute(conn)
        .await
        .expect("worker");
}

async fn visible(conn: &mut PgConnection) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM jobs")
        .fetch_one(conn)
        .await
        .expect("count")
}

async fn insert(conn: &mut PgConnection, tenant: TenantId) -> Result<(), sqlx::Error> {
    insert_payload(conn, tenant, "{}").await
}

async fn insert_payload(
    conn: &mut PgConnection,
    tenant: TenantId,
    payload: &str,
) -> Result<(), sqlx::Error> {
    let NewJob { id, .. } = job(now());
    sqlx::query(
        "INSERT INTO jobs (id, tenant_id, kind, payload, run_at, max_attempts) \
         VALUES ($1, $2, 'test.greet', $3, now(), 1)",
    )
    .bind(id.as_uuid())
    .bind(tenant.as_uuid())
    .bind(payload)
    .execute(conn)
    .await
    .map(|_| ())
}

/// Two tenants with one job each.
async fn two_tenants(env: &PostgresEnv) -> [TenantId; 2] {
    let tenants = [
        fixture(&env.store, 0).await.tenant,
        fixture(&env.store, 0).await.tenant,
    ];
    for tenant in tenants {
        let enqueued = env.store.enqueue(tenant, vec![job(now())]).await;
        enqueued.expect("enqueue");
    }
    tenants
}

#[tokio::test]
async fn without_a_setting_no_job_is_visible_or_writable() {
    let env = require_pg!();
    let [a, _] = two_tenants(&env).await;
    let mut conn = app_conn(&env).await;
    assert_eq!(visible(&mut conn).await, 0);
    let refused = insert(&mut conn, a).await.expect_err("no tenant");
    assert_eq!(code(&refused), "42501", "{refused}");
    for sql in ["DELETE FROM jobs", "UPDATE jobs SET attempts = 1"] {
        let done = sqlx::query(sql).execute(&mut conn).await.expect(sql);
        assert_eq!(done.rows_affected(), 0, "{sql}");
    }
    // Only the exact value opens it.
    let mut tx = conn.begin().await.expect("tx");
    for value in ["", "off", "true", "ON"] {
        set_worker(&mut tx, value).await;
        assert_eq!(visible(&mut tx).await, 0, "{value:?}");
    }
}

#[tokio::test]
async fn a_tenant_sees_and_writes_only_its_own_jobs() {
    let env = require_pg!();
    let [a, b] = two_tenants(&env).await;
    let mut conn = app_conn(&env).await;
    let mut tx = conn.begin().await.expect("tx");
    set_tenant(&mut tx, a.as_uuid()).await;
    assert_eq!(visible(&mut tx).await, 1);
    insert(&mut tx, a).await.expect("its own");
    let done = sqlx::query("DELETE FROM jobs WHERE tenant_id = $1")
        .bind(b.as_uuid())
        .execute(&mut *tx)
        .await
        .expect("delete");
    assert_eq!(done.rows_affected(), 0);
    let refused = insert(&mut tx, b).await.expect_err("another tenant");
    assert_eq!(code(&refused), "42501", "{refused}");
}

#[tokio::test]
async fn the_worker_sees_every_job_and_nothing_else() {
    let env = require_pg!();
    let [a, _] = two_tenants(&env).await;
    let mut conn = app_conn(&env).await;
    let mut tx = conn.begin().await.expect("tx");
    set_worker(&mut tx, "on").await;
    assert_eq!(visible(&mut tx).await, 2);
    for table in [
        "tenants",
        "staff",
        "bookings",
        "booking_email_tokens",
        "agenda_entries",
    ] {
        let sql = sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}"));
        let count: i64 = sqlx::query_scalar(sql)
            .fetch_one(&mut *tx)
            .await
            .expect("count");
        assert_eq!(count, 0, "{table}");
    }
    // A job is always stored on behalf of its tenant.
    let refused = insert(&mut tx, a).await.expect_err("no tenant");
    assert_eq!(code(&refused), "42501", "{refused}");
}

/// What a job is and whose it is cannot change.
#[tokio::test]
async fn only_the_progress_of_a_job_can_be_updated() {
    let env = require_pg!();
    two_tenants(&env).await;
    let columns: Vec<String> = sqlx::query_scalar(
        "SELECT column_name::text FROM information_schema.column_privileges \
         WHERE grantee = 'tempro_app' AND table_name = 'jobs' AND privilege_type = 'UPDATE' \
         ORDER BY 1",
    )
    .fetch_all(&env.admin)
    .await
    .expect("grants");
    assert_eq!(
        columns,
        [
            "attempts",
            "failed_at",
            "last_error",
            "locked_until",
            "run_at"
        ]
    );
    let mut conn = app_conn(&env).await;
    let mut tx = conn.begin().await.expect("tx");
    set_worker(&mut tx, "on").await;
    let refused = sqlx::query("UPDATE jobs SET payload = '{}'")
        .execute(&mut *tx)
        .await
        .expect_err("no grant");
    assert_eq!(code(&refused), "42501", "{refused}");
}

#[tokio::test]
async fn the_worker_setting_never_outlives_its_transaction() {
    let env = require_pg!();
    let [a, _] = two_tenants(&env).await;
    let options = env.store.pool().connect_options().as_ref().clone();
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("pool");
    let store = tempro_storage::PostgresStore::from_pool(pool);

    // The same connection claims and settles for both tenants.
    let batch = store.claim(claim(9)).await.expect("claim");
    assert_eq!(batch.jobs.len(), 2);
    let mut conn = store.pool().acquire().await.expect("connection");
    assert_eq!(visible(&mut conn).await, 0);
    drop(conn);
    for job in batch.jobs {
        let done = store.complete(job.claim()).await;
        assert_eq!(done, Ok(Settlement::Applied));
    }
    store.enqueue(a, vec![job(now())]).await.expect("enqueue");
    let mut conn = store.pool().acquire().await.expect("connection");
    assert_eq!(visible(&mut conn).await, 0);
}

/// Another worker in the middle of a claim is skipped, not waited for.
#[tokio::test]
async fn a_locked_job_is_skipped() {
    let env = require_pg!();
    two_tenants(&env).await;
    let mut conn = app_conn(&env).await;
    let mut tx = conn.begin().await.expect("tx");
    set_worker(&mut tx, "on").await;
    sqlx::query("SELECT 1 FROM jobs ORDER BY run_at, id LIMIT 1 FOR UPDATE")
        .execute(&mut *tx)
        .await
        .expect("lock");
    let claiming = env.store.claim(claim(9));
    let batch = tokio::time::timeout(std::time::Duration::from_secs(5), claiming)
        .await
        .expect("does not wait")
        .expect("claim");
    assert_eq!(batch.jobs.len(), 1);
}

/// Producers cannot build such a job; the table refuses it as well.
#[tokio::test]
async fn a_payload_that_is_no_object_is_refused() {
    let env = require_pg!();
    let tenant = fixture(&env.store, 0).await.tenant;
    let mut conn = super::admin_conn(&env).await;
    insert_payload(&mut conn, tenant, "{}")
        .await
        .expect("object");
    let refused = insert_payload(&mut conn, tenant, "[]").await;
    assert_eq!(code(&refused.expect_err("array")), "23514");
}

#[tokio::test]
async fn the_index_serves_the_claim_query() {
    let env = require_pg!();
    let mut conn = super::admin_conn(&env).await;
    // The table is empty: only what the index can do matters.
    for sql in ["SET enable_seqscan = off", "SET enable_bitmapscan = off"] {
        sqlx::query(sql).execute(&mut conn).await.expect(sql);
    }
    let explain = format!("EXPLAIN {}", tempro_storage::POSTGRES_CLAIM);
    let plan: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(explain))
        .bind(vec!["test.greet"])
        .bind(1_i64)
        .bind(2_i64)
        .bind("lease_expired")
        .bind(5_i64)
        .fetch_all(&mut conn)
        .await
        .expect("plan");
    let plan = plan.join("\n");
    assert!(plan.contains("jobs_due_idx"), "{plan}");
    assert!(!plan.contains("Sort"), "{plan}");
}
