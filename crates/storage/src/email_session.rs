//! The session operations behind the emails about a booking.

use std::future::Future;

use tempro_core::StorageError;
use uuid::Uuid;

/// A token of an email to insert.
#[derive(Debug)]
pub(crate) struct EmailTokenRow {
    pub(crate) token_hash: Vec<u8>,
    pub(crate) booking: Uuid,
    pub(crate) job: Uuid,
    pub(crate) purpose: &'static str,
    pub(crate) start: i64,
}

/// Emails inside the transaction of a tenant.
pub(crate) trait EmailSession: Send {
    /// From now on the transaction waits a limited time for a lock. SQLite
    /// always does.
    fn limit_lock_wait(&mut self) -> impl Future<Output = Result<(), StorageError>> + Send;

    /// Whether another job stored a token for the same purpose and start.
    fn has_token_of_another_job(
        &mut self,
        row: &EmailTokenRow,
    ) -> impl Future<Output = Result<bool, StorageError>> + Send;

    fn insert_email_token(
        &mut self,
        row: &EmailTokenRow,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
}

/// [`EmailSession`] for a session with `tx` and `tenant` fields. The SQL only
/// differs in how a bound instant (`$start`) is written.
macro_rules! email_queries {
    ($start:literal) => {
        async fn has_token_of_another_job(
            &mut self,
            row: &EmailTokenRow,
        ) -> Result<bool, StorageError> {
            let found = db(sqlx::query(concat!(
                "SELECT 1 FROM booking_email_tokens \
                 WHERE tenant_id = $1 AND booking_id = $2 AND purpose = $3 AND start_at = ",
                $start,
                " AND job_id <> $5 LIMIT 1"
            ))
            .bind(self.tenant)
            .bind(row.booking)
            .bind(row.purpose)
            .bind(row.start)
            .bind(row.job)
            .fetch_optional(&mut *self.tx)
            .await)?;
            Ok(found.is_some())
        }

        async fn insert_email_token(&mut self, row: &EmailTokenRow) -> Result<(), StorageError> {
            known(
                sqlx::query(concat!(
                    "INSERT INTO booking_email_tokens \
                     (tenant_id, booking_id, purpose, start_at, job_id, token_hash) \
                     VALUES ($1, $2, $3, ",
                    $start,
                    ", $5, $6)"
                ))
                .bind(self.tenant)
                .bind(row.booking)
                .bind(row.purpose)
                .bind(row.start)
                .bind(row.job)
                .bind(&row.token_hash)
                .execute(&mut *self.tx)
                .await,
            )
        }
    };
}

pub(crate) use email_queries;
