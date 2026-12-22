//! PostgreSQL: what the snapshot detects, the state left by the down of the
//! tenant isolation, and atomic downs.

use sqlx::{Connection, PgConnection, PgPool};
use tempro_storage::{RevertError, migrate_postgres};
use uuid::Uuid;

use crate::round_trip::{Postgres, Schema};
use crate::snapshot::{self, assert_same};

const TABLES: [&str; 4] = ["tenants", "staff", "agenda_entries", "idempotency_keys"];

/// The round trip proves nothing if the snapshot misses a difference.
#[tokio::test]
async fn the_snapshot_detects_schema_changes() {
    let Some(db) = Postgres::new().await else {
        return;
    };
    db.up_to(2).await;
    let mut conn = db.pool().acquire().await.expect("connection");
    let expected = snapshot::postgres(&mut conn).await;

    for change in [
        "ALTER TABLE staff ADD COLUMN extra text",
        "ALTER TABLE staff ALTER COLUMN config_version DROP DEFAULT",
        "ALTER TABLE agenda_entries ALTER COLUMN kind DROP NOT NULL",
        "ALTER TABLE agenda_entries DROP CONSTRAINT agenda_entries_no_overlap",
        "ALTER TABLE agenda_entries DISABLE TRIGGER agenda_entries_one_way_status",
        "DROP TRIGGER agenda_entries_one_way_status ON agenda_entries",
        "DROP INDEX agenda_entries_booking_idx",
        "CREATE OR REPLACE FUNCTION agenda_entries_one_way_status() RETURNS trigger \
         LANGUAGE plpgsql AS 'BEGIN RETURN NEW; END'",
        "REVOKE EXECUTE ON FUNCTION agenda_entries_one_way_status() FROM PUBLIC",
        "ALTER TABLE staff DISABLE ROW LEVEL SECURITY",
        "ALTER TABLE staff NO FORCE ROW LEVEL SECURITY",
        "DROP POLICY tenant_isolation ON staff",
        "ALTER POLICY tenant_isolation ON staff USING (true)",
        "GRANT DELETE ON staff TO tempro_app",
        "GRANT REFERENCES (id) ON staff TO tempro_app",
        "REVOKE INSERT ON tenants FROM tempro_app",
        "GRANT CREATE ON SCHEMA public TO tempro_app",
        "ALTER DEFAULT PRIVILEGES GRANT SELECT ON TABLES TO tempro_app",
        "CREATE SEQUENCE extra",
        "CREATE TYPE extra AS ENUM ('a')",
        "CREATE VIEW extra AS SELECT 1 AS one",
    ] {
        assert_ne!(changed(&mut conn, change).await, expected, "{change}");
    }

    for no_change in [
        "ALTER TABLE staff ADD COLUMN extra text; ALTER TABLE staff DROP COLUMN extra",
        "CREATE TABLE extra (id int); GRANT SELECT ON extra TO tempro_app; DROP TABLE extra",
        "GRANT DELETE ON staff TO tempro_app; REVOKE DELETE ON staff FROM tempro_app",
    ] {
        let actual = changed(&mut conn, no_change).await;
        assert_same(&expected, &actual, no_change);
    }
}

/// The snapshot after `sql`, which is rolled back.
async fn changed(conn: &mut PgConnection, sql: &'static str) -> snapshot::Snapshot {
    let mut tx = conn.begin().await.expect("tx");
    sqlx::raw_sql(sql).execute(&mut *tx).await.expect("change");
    let snapshot = snapshot::postgres(&mut tx).await;
    tx.rollback().await.expect("rollback");
    snapshot
}

/// Rows of `table` visible through `pool`, or the SQLSTATE of the failure.
async fn count(pool: &PgPool, table: &str) -> Result<i64, String> {
    let sql = sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}"));
    sqlx::query_scalar(sql).fetch_one(pool).await.map_err(|e| {
        let code = e
            .as_database_error()
            .and_then(sqlx::error::DatabaseError::code);
        code.expect("SQLSTATE").into_owned()
    })
}

/// Without isolation the application role must not reach any row.
#[tokio::test]
async fn reverting_the_tenant_isolation_fails_closed_and_keeps_the_data() {
    let Some(db) = Postgres::new().await else {
        return;
    };
    db.up_to(2).await;
    sqlx::query("INSERT INTO tenants (id) VALUES ($1)")
        .bind(Uuid::new_v4())
        .execute(db.pool())
        .await
        .expect("tenant");
    let app = PgPool::connect(&db.database.app_url).await.expect("app");
    for table in TABLES {
        assert_eq!(count(&app, table).await, Ok(0), "{table}: hidden by RLS");
    }

    assert_eq!(db.revert(1).await, Ok(vec![2]));

    for table in TABLES {
        let denied = Err("42501".to_owned());
        assert_eq!(count(&app, table).await, denied, "{table}");
    }
    assert_eq!(count(db.pool(), "tenants").await, Ok(1), "data is kept");
    let role: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT FROM pg_roles WHERE rolname = 'tempro_app')")
            .fetch_one(db.pool())
            .await
            .expect("role");
    assert!(role, "the cluster-wide role is kept");

    migrate_postgres(&db.database.admin_url).await.expect("up");
    for table in TABLES {
        assert_eq!(count(&app, table).await, Ok(0), "{table}: usable again");
    }
}

/// A down that fails half-way leaves its version applied and intact.
#[tokio::test]
async fn a_failed_down_is_rolled_back() {
    let Some(db) = Postgres::new().await else {
        return;
    };
    db.up_to(2).await;
    // The down of 0002 reaches this policy last, after its other statements.
    db.execute("DROP POLICY tenant_isolation ON tenants").await;
    let before = db.snapshot().await;

    let error = db.revert(1).await.expect_err("missing policy");

    assert!(matches!(error, RevertError::Migrate(_)), "{error}");
    assert_same(&before, &db.snapshot().await, "after the failed down");
    assert_eq!(db.applied().await, [1, 2]);
}
