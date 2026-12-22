//! An unsafe revert fails before anything changes, on both backends. The
//! cases that need a broken set of migrations are unit tests of the crate.

use tempro_storage::{Backend, RevertError, revert_postgres, revert_sqlite, schema_version};

use crate::latest;
use crate::round_trip::{Postgres, Schema, Sqlite};

/// `revert(target)` fails with `expected` and leaves the database alone.
async fn refuses(db: &impl Schema, target: i64, expected: RevertError) {
    let before = (db.snapshot().await, db.applied().await);
    assert_eq!(db.revert(target).await, Err(expected));
    assert_eq!((db.snapshot().await, db.applied().await), before);
}

async fn unsafe_reverts_are_refused(db: &impl Schema, backend: Backend) {
    let latest = latest(db.migrator());
    assert_eq!(schema_version(backend), latest);
    db.up_to(latest).await;

    for target in [0, -1, latest + 1, i64::MAX] {
        refuses(db, target, RevertError::UnknownTarget { target, latest }).await;
    }

    // Already there: nothing to do.
    let before = db.snapshot().await;
    assert_eq!(db.revert(latest).await, Ok(vec![]));
    assert_eq!(db.snapshot().await, before);

    // Applied by a newer binary, which is the one that has its down.
    db.execute(
        "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time) \
         SELECT 999999999, 'future', success, checksum, 0 FROM _sqlx_migrations WHERE version = 1",
    )
    .await;
    refuses(db, 1, RevertError::UnknownApplied(999_999_999)).await;
}

#[tokio::test]
async fn sqlite_refuses_unsafe_reverts() {
    unsafe_reverts_are_refused(&Sqlite::new().await, Backend::Sqlite).await;
}

#[tokio::test]
async fn postgres_refuses_unsafe_reverts() {
    let Some(db) = Postgres::new().await else {
        return;
    };
    unsafe_reverts_are_refused(&db, Backend::Postgres).await;
}

#[tokio::test]
async fn postgres_refuses_a_migration_whose_up_was_different() {
    let Some(db) = Postgres::new().await else {
        return;
    };
    db.up_to(latest(db.migrator())).await;
    db.execute("UPDATE _sqlx_migrations SET checksum = '\\x00' WHERE version = 2")
        .await;
    refuses(&db, 1, RevertError::ChecksumMismatch(2)).await;
}

/// The target is checked first: no connection, and no file created.
#[tokio::test]
async fn an_invalid_target_never_opens_the_database() {
    let unreachable = "postgres://nobody@127.0.0.1:1/none";
    assert!(matches!(
        revert_postgres(unreachable, 0).await,
        Err(RevertError::UnknownTarget { target: 0, .. })
    ));

    let missing = std::env::temp_dir().join(format!("tempro-{}.db", uuid::Uuid::new_v4()));
    let url = format!("sqlite://{}", missing.to_string_lossy().replace('\\', "/"));
    assert!(matches!(
        revert_sqlite(&url, 0).await,
        Err(RevertError::UnknownTarget { target: 0, .. })
    ));
    // A mistyped path is an error, not a new empty database.
    assert!(matches!(
        revert_sqlite(&format!("{url}?mode=rwc"), 1).await,
        Err(RevertError::Storage(_))
    ));
    assert!(!missing.exists());
}
