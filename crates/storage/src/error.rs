//! Mapping of driver errors to [`StorageError`].

use std::time::Duration;

use sqlx::sqlite::SqliteError;
use tempro_core::StorageError;

/// How long a command waits for a free connection.
pub(crate) const ACQUIRE_TIMEOUT: Duration = Duration::from_secs(5);

/// SQLSTATE of an exclusion constraint violation: the PostgreSQL overlap
/// guard fired.
pub(crate) const EXCLUSION_VIOLATION: &str = "23P01";
/// SQLSTATE of a foreign key violation.
pub(crate) const FOREIGN_KEY_VIOLATION: &str = "23503";

/// The SQLSTATE of a database error, if any.
pub(crate) fn sqlstate(error: &sqlx::Error) -> Option<String> {
    error
        .as_database_error()
        .and_then(sqlx::error::DatabaseError::code)
        .map(std::borrow::Cow::into_owned)
}

/// A backend failure. The message never carries connection details: driver
/// configuration errors are replaced by a fixed text.
pub(crate) fn backend(error: &sqlx::Error) -> StorageError {
    match error {
        sqlx::Error::Configuration(_) => {
            StorageError::Backend("invalid database configuration".to_owned())
        }
        other if is_transient(other) => StorageError::Unavailable(other.to_string()),
        other => StorageError::Backend(other.to_string()),
    }
}

/// Whether the same statement can work later: no free connection, a lost
/// one, or a server that is busy, restarting or resolving a conflict.
fn is_transient(error: &sqlx::Error) -> bool {
    match error {
        sqlx::Error::PoolTimedOut | sqlx::Error::Io(_) => true,
        sqlx::Error::Database(database) => {
            let code = database.code().unwrap_or_default();
            if database.try_downcast_ref::<SqliteError>().is_some() {
                // SQLITE_BUSY and SQLITE_LOCKED; the low byte of an extended
                // code is the primary one.
                return code.parse().is_ok_and(|c: i32| matches!(c & 0xff, 5 | 6));
            }
            // Connection exceptions, too many connections, shutdown, crash
            // and start of the server, and the two rolled back conflicts.
            code.starts_with("08")
                || ["53300", "57P01", "57P02", "57P03"].contains(&&*code)
                || [DEADLOCK_DETECTED, SERIALIZATION_FAILURE].contains(&&*code)
        }
        _ => false,
    }
}

/// Shorthand for `.map_err(error::backend)` on driver results.
pub(crate) fn db<T>(result: Result<T, sqlx::Error>) -> Result<T, StorageError> {
    result.map_err(|e| backend(&e))
}

/// SQLSTATE of a deadlock the server resolved by aborting this transaction:
/// two concurrent inserts of overlapping ranges each wait for the other's
/// uncommitted exclusion-constraint entry.
pub(crate) const DEADLOCK_DETECTED: &str = "40P01";
/// SQLSTATE of a serialization failure (never raised at `READ COMMITTED`,
/// handled alongside the deadlock for safety).
pub(crate) const SERIALIZATION_FAILURE: &str = "40001";
