//! The embedded migrations: which version they reach and how to go back.
//!
//! Reverting is a deliberate operation of an operator. It loses the data
//! written to whatever the reverted migrations added, and a normal rollback
//! does not need it: every migration follows expand/contract, so the previous
//! binary keeps working on the newer schema.
//!
//! `Migrator::undo` of sqlx skips an applied migration that has no down and
//! never compares checksums. [`revert`] refuses both before changing anything,
//! under the same lock that `Migrator::run` takes.

use std::collections::HashMap;

use sqlx::migrate::{Migrate, MigrateError, Migration, Migrator};
use tempro_core::StorageError;

use crate::backend::Backend;
use crate::{postgres, sqlite};

/// Why a revert was refused or failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RevertError {
    /// The target is not a version of this binary. 0 (an empty database) is
    /// not one either: reverting to it would drop every table.
    #[error("cannot revert to version {target}: this binary has versions 1 to {latest}")]
    UnknownTarget {
        /// The requested version.
        target: i64,
        /// The highest version of this binary.
        latest: i64,
    },
    /// The database has a migration this binary does not know, so it cannot
    /// revert it nor tell whether the older ones can be.
    #[error(
        "the database has migration {0}, unknown to this binary; \
         revert with the version of tempro that applied it"
    )]
    UnknownApplied(i64),
    /// An earlier run left this migration half-way.
    #[error("migration {0} is marked as failed; repair the database first")]
    Dirty(i64),
    /// The up that was applied is not the one the down was written for.
    #[error("migration {0} was applied with a different content than in this binary")]
    ChecksumMismatch(i64),
    /// The migration has no down.
    #[error("migration {0} has no down and cannot be reverted")]
    Irreversible(i64),
    /// The database failed while reading its state or running a down.
    #[error("revert failed: {0}")]
    Migrate(String),
    /// The database could not be opened.
    #[error(transparent)]
    Storage(#[from] StorageError),
}

impl From<MigrateError> for RevertError {
    fn from(error: MigrateError) -> Self {
        Self::Migrate(error.to_string())
    }
}

/// The schema version of `backend` this binary migrates to: the highest
/// embedded migration.
#[must_use]
pub fn schema_version(backend: Backend) -> i64 {
    latest(match backend {
        Backend::Sqlite => &sqlite::MIGRATOR,
        Backend::Postgres => &postgres::MIGRATOR,
    })
}

fn latest(migrator: &Migrator) -> i64 {
    migrator.iter().map(|m| m.version).max().unwrap_or(0)
}

/// Whether `target` is a version of `migrator`. Needs no database, so callers
/// check it before opening one.
pub(crate) fn check_target(migrator: &Migrator, target: i64) -> Result<(), RevertError> {
    if target >= 1 && migrator.version_exists(target) {
        return Ok(());
    }
    Err(RevertError::UnknownTarget {
        target,
        latest: latest(migrator),
    })
}

/// Reverts every applied migration newer than `target`, newest first, and
/// returns their versions. Nothing changes when any of them is unsafe to
/// revert.
///
/// Each down commits together with the removal of its bookkeeping row (on
/// both backends), but there is one transaction per version, not one for all:
/// if a down fails, the newer versions stay reverted, the failed one stays
/// applied and running this again resumes there. A down starting with
/// `-- no-transaction` runs outside of any transaction and can stop half-way.
///
/// On an error the migration lock is still held: the caller must close the
/// connection, which releases it.
pub(crate) async fn revert<C: Migrate>(
    migrator: &Migrator,
    conn: &mut C,
    target: i64,
) -> Result<Vec<i64>, RevertError> {
    check_target(migrator, target)?;
    let table = &*migrator.table_name;
    // PostgreSQL: an advisory lock. SQLite has none: of two concurrent
    // reverts, the loser fails on its first missing object and rolls back.
    conn.lock().await?;
    conn.ensure_migrations_table(table).await?;
    let downs = plan(migrator, conn, table, target).await?;
    for down in &downs {
        conn.revert(table, down).await?;
    }
    conn.unlock().await?;
    Ok(downs.iter().map(|down| down.version).collect())
}

/// The downs to run, newest first, once all of them are known to be safe.
async fn plan<'m, C: Migrate>(
    migrator: &'m Migrator,
    conn: &mut C,
    table: &str,
    target: i64,
) -> Result<Vec<&'m Migration>, RevertError> {
    if let Some(version) = conn.dirty_version(table).await? {
        return Err(RevertError::Dirty(version));
    }
    let (downs, ups): (Vec<_>, Vec<_>) = migrator
        .iter()
        .partition(|m| m.migration_type.is_down_migration());
    let by_version = |migrations: Vec<&'m Migration>| -> HashMap<i64, &'m Migration> {
        migrations.into_iter().map(|m| (m.version, m)).collect()
    };
    let (downs, ups) = (by_version(downs), by_version(ups));

    let mut applied = conn.list_applied_migrations(table).await?;
    applied.sort_by_key(|m| std::cmp::Reverse(m.version));
    if let Some(unknown) = applied.iter().find(|m| !ups.contains_key(&m.version)) {
        return Err(RevertError::UnknownApplied(unknown.version));
    }
    applied
        .iter()
        .filter(|m| m.version > target)
        .map(|m| {
            if ups[&m.version].checksum != m.checksum {
                return Err(RevertError::ChecksumMismatch(m.version));
            }
            let down = downs.get(&m.version).copied();
            down.ok_or(RevertError::Irreversible(m.version))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use sqlx::migrate::MigrationType::{self, ReversibleDown, ReversibleUp, Simple};
    use sqlx::{Connection, SqlStr, SqliteConnection};

    use super::*;

    fn migration(version: i64, kind: MigrationType, sql: &'static str) -> Migration {
        let sql = SqlStr::from_static(sql);
        Migration::new(version, "test".into(), kind, sql, false)
    }

    /// Versions 1 to 3, each creating one table.
    fn migrations() -> Vec<Migration> {
        vec![
            migration(1, ReversibleUp, "CREATE TABLE a (id)"),
            migration(1, ReversibleDown, "DROP TABLE a"),
            migration(2, ReversibleUp, "CREATE TABLE b (id)"),
            migration(2, ReversibleDown, "DROP TABLE b"),
            migration(3, ReversibleUp, "CREATE TABLE c (id)"),
            migration(3, ReversibleDown, "DROP TABLE c"),
        ]
    }

    /// An in-memory database with every migration of `migrator` applied.
    async fn migrated(migrator: &Migrator) -> SqliteConnection {
        let mut conn = SqliteConnection::connect("sqlite::memory:")
            .await
            .expect("connect");
        migrator.run(&mut conn).await.expect("up");
        conn
    }

    /// Tables and applied versions.
    async fn state(conn: &mut SqliteConnection) -> (Vec<String>, Vec<i64>) {
        let tables = sqlx::query_scalar(
            "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE '\\_%' ESCAPE '\\' \
             ORDER BY name",
        )
        .fetch_all(&mut *conn)
        .await
        .expect("tables");
        let versions = sqlx::query_scalar("SELECT version FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&mut *conn)
            .await
            .expect("versions");
        (tables, versions)
    }

    fn tables(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[tokio::test]
    async fn reverts_newest_first_down_to_the_target() {
        let migrator = Migrator::with_migrations(migrations());
        let mut conn = migrated(&migrator).await;

        assert_eq!(revert(&migrator, &mut conn, 1).await, Ok(vec![3, 2]));
        assert_eq!(state(&mut conn).await, (tables(&["a"]), vec![1]));
        assert_eq!(revert(&migrator, &mut conn, 1).await, Ok(vec![]));
        // Not applied, but known and nothing is newer.
        assert_eq!(revert(&migrator, &mut conn, 2).await, Ok(vec![]));
        assert_eq!(state(&mut conn).await, (tables(&["a"]), vec![1]));
    }

    #[tokio::test]
    async fn refuses_before_reverting_anything() {
        let full = Migrator::with_migrations(migrations());
        let without = |version, kind| {
            let mut kept = migrations();
            kept.retain(|m| (m.version, m.migration_type) != (version, kind));
            kept
        };
        let mut no_down = without(2, ReversibleDown);
        let mut plain = no_down.clone();
        plain.retain(|m| m.version != 2);
        plain.push(migration(2, Simple, "CREATE TABLE b (id)"));
        let mut edited = without(2, ReversibleUp);
        edited.push(migration(2, ReversibleUp, "CREATE TABLE b (id, x)"));
        let mut older = migrations();
        older.retain(|m| m.version != 3);
        no_down.sort();

        for (migrations, target, expected) in [
            (no_down, 1, RevertError::Irreversible(2)),
            (plain, 1, RevertError::Irreversible(2)),
            (edited, 1, RevertError::ChecksumMismatch(2)),
            (older, 1, RevertError::UnknownApplied(3)),
            (
                migrations(),
                0,
                RevertError::UnknownTarget {
                    target: 0,
                    latest: 3,
                },
            ),
        ] {
            let mut conn = migrated(&full).await;
            let before = state(&mut conn).await;
            let migrator = Migrator::with_migrations(migrations);
            let result = revert(&migrator, &mut conn, target).await;
            assert_eq!(result, Err(expected));
            assert_eq!(state(&mut conn).await, before);
        }
    }

    #[tokio::test]
    async fn refuses_a_migration_marked_as_failed() {
        let migrator = Migrator::with_migrations(migrations());
        let mut conn = migrated(&migrator).await;
        sqlx::query("UPDATE _sqlx_migrations SET success = FALSE WHERE version = 3")
            .execute(&mut conn)
            .await
            .expect("update");
        let before = state(&mut conn).await;
        let result = revert(&migrator, &mut conn, 1).await;
        assert_eq!(result, Err(RevertError::Dirty(3)));
        assert_eq!(state(&mut conn).await, before);
    }

    #[tokio::test]
    async fn a_failed_down_rolls_back_only_its_version_and_can_be_resumed() {
        let mut broken = migrations();
        broken.retain(|m| (m.version, m.migration_type) != (2, ReversibleDown));
        broken.push(migration(
            2,
            ReversibleDown,
            "DROP TABLE b; DROP TABLE missing",
        ));
        let broken = Migrator::with_migrations(broken);
        let mut conn = migrated(&broken).await;

        let error = revert(&broken, &mut conn, 1).await.expect_err("broken");
        assert!(matches!(error, RevertError::Migrate(_)), "{error}");
        assert_eq!(state(&mut conn).await, (tables(&["a", "b"]), vec![1, 2]));

        let fixed = Migrator::with_migrations(migrations());
        assert_eq!(revert(&fixed, &mut conn, 1).await, Ok(vec![2]));
        assert_eq!(state(&mut conn).await, (tables(&["a"]), vec![1]));
    }
}
