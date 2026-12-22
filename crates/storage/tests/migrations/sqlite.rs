//! SQLite: what the snapshot detects.

use sqlx::{Connection, SqliteConnection};

use crate::round_trip::{Schema, Sqlite};
use crate::snapshot::{self, assert_same};

/// The round trip proves nothing if the snapshot misses a difference.
#[tokio::test]
async fn the_snapshot_detects_schema_changes() {
    let db = Sqlite::new().await;
    db.up_to(1).await;
    let mut conn = db.pool().acquire().await.expect("connection");
    let expected = snapshot::sqlite(&mut conn).await;

    for change in [
        "ALTER TABLE staff ADD COLUMN extra TEXT",
        "DROP INDEX agenda_entries_booking_idx",
        "DROP TRIGGER agenda_entries_one_way_status",
        "DROP TABLE idempotency_keys",
        "CREATE VIEW v AS SELECT 1",
        // Same columns, one check less.
        "DROP TABLE idempotency_keys; DROP TABLE agenda_entries; DROP TABLE staff; \
         CREATE TABLE staff (tenant_id BLOB NOT NULL REFERENCES tenants (id) \
         CHECK (length(tenant_id) = 16), id BLOB NOT NULL CHECK (length(id) = 16), \
         config_version INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (tenant_id, id), \
         UNIQUE (tenant_id, id)) STRICT",
    ] {
        assert_ne!(changed(&mut conn, change).await, expected, "{change}");
    }

    for no_change in [
        "ALTER TABLE staff ADD COLUMN extra TEXT; ALTER TABLE staff DROP COLUMN extra",
        "ALTER TABLE staff RENAME TO other; ALTER TABLE other RENAME TO staff",
    ] {
        let actual = changed(&mut conn, no_change).await;
        assert_same(&expected, &actual, no_change);
    }
}

/// The snapshot after `sql`, which is rolled back.
async fn changed(conn: &mut SqliteConnection, sql: &'static str) -> snapshot::Snapshot {
    let mut tx = conn.begin().await.expect("tx");
    sqlx::raw_sql(sql).execute(&mut *tx).await.expect("change");
    let snapshot = snapshot::sqlite(&mut tx).await;
    tx.rollback().await.expect("rollback");
    snapshot
}
