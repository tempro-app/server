//! Mapping of driver errors to [`StorageError`].

use std::time::Duration;

use sqlx::postgres::{PgDatabaseError, PgSeverity};
use sqlx::sqlite::SqliteError;
use tempro_core::StorageError;

/// How long a command waits for a free connection.
pub const ACQUIRE_TIMEOUT: Duration = Duration::from_secs(5);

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
            // Connection exceptions, too many connections, a lock that was not
            // free in time, shutdown, crash and start of the server, and the
            // two rolled back conflicts.
            code.starts_with("08")
                || ["53300", "55P03", "57P01", "57P02", "57P03"].contains(&&*code)
                || [DEADLOCK_DETECTED, SERIALIZATION_FAILURE].contains(&&*code)
        }
        _ => false,
    }
}

/// Shorthand for `.map_err(error::backend)` on driver results.
pub(crate) fn db<T>(result: Result<T, sqlx::Error>) -> Result<T, StorageError> {
    result.map_err(|e| backend(&e))
}

/// The result of a `COMMIT`. Losing the database meanwhile leaves the outcome
/// unknown; an answer that refuses the commit means nothing was stored.
pub(crate) fn committed(result: Result<(), sqlx::Error>) -> Result<(), StorageError> {
    result.map_err(|error| {
        if let sqlx::Error::Database(refusal) = &error {
            let severity = refusal
                .try_downcast_ref::<PgDatabaseError>()
                .map(PgDatabaseError::severity);
            if !ends_session(severity, &refusal.code().unwrap_or_default()) {
                return backend(&error);
            }
        }
        StorageError::OutcomeUnknown(error.to_string())
    })
}

/// Whether the server gave up the session (a shutdown or crash is fatal or a
/// panic), lost the connection or cannot tell whether the commit completed.
fn ends_session(severity: Option<PgSeverity>, code: &str) -> bool {
    matches!(severity, Some(PgSeverity::Fatal | PgSeverity::Panic))
        || code.starts_with("08")
        || code == "40003"
}

/// SQLSTATE of a deadlock the server resolved by aborting this transaction:
/// two concurrent inserts of overlapping ranges each wait for the other's
/// uncommitted exclusion-constraint entry.
pub(crate) const DEADLOCK_DETECTED: &str = "40P01";
/// SQLSTATE of a serialization failure (never raised at `READ COMMITTED`,
/// handled alongside the deadlock for safety).
pub(crate) const SERIALIZATION_FAILURE: &str = "40001";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_commit_without_a_definite_answer_has_an_unknown_outcome() {
        for error in [
            sqlx::Error::Io(std::io::ErrorKind::ConnectionReset.into()),
            sqlx::Error::Protocol("unexpected answer".to_owned()),
            sqlx::Error::WorkerCrashed,
        ] {
            let expected = StorageError::OutcomeUnknown(error.to_string());
            assert_eq!(committed(Err(error)), Err(expected));
        }
        let (fatal, panic) = (Some(PgSeverity::Fatal), Some(PgSeverity::Panic));
        let error = Some(PgSeverity::Error);
        assert!(ends_session(fatal, "57P01"));
        assert!(ends_session(panic, "53100"));
        assert!(ends_session(error, "08006"));
        assert!(ends_session(error, "40003"));
        for code in ["40001", "40P01", "53100", "23P01"] {
            assert!(!ends_session(error, code), "{code}");
        }
        assert!(!ends_session(None, "5"), "SQLITE_BUSY");
    }
}
