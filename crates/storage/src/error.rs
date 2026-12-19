//! Mapping of driver errors to [`StorageError`].

use tempro_core::StorageError;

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
    StorageError::Backend(match error {
        sqlx::Error::Configuration(_) => "invalid database configuration".to_owned(),
        other => other.to_string(),
    })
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
