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
    pub(crate) created: i64,
}

/// Emails inside the transaction of a tenant.
pub(crate) trait EmailSession: Send {
    /// From now on the transaction waits a limited time for a lock. SQLite
    /// always does.
    fn limit_lock_wait(&mut self) -> impl Future<Output = Result<(), StorageError>> + Send;

    /// The job that stored a token to remind of this start, if any did.
    fn job_that_reminded(
        &mut self,
        booking: Uuid,
        start: i64,
    ) -> impl Future<Output = Result<Option<Uuid>, StorageError>> + Send;

    /// Whether an earlier attempt of the job stored a token.
    fn job_has_token(
        &mut self,
        booking: Uuid,
        job: Uuid,
    ) -> impl Future<Output = Result<bool, StorageError>> + Send;

    /// How many jobs stored a token after `since` for one of
    /// [`BookingEmail::LIMITED`] to the same address. Upper and lower case
    /// count as the same, outside ASCII only as far as the database knows them.
    fn count_limited(
        &mut self,
        address: &str,
        since: i64,
    ) -> impl Future<Output = Result<i64, StorageError>> + Send;

    fn insert_email_token(
        &mut self,
        row: &EmailTokenRow,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
}

/// [`EmailSession`] for a session with `tx` and `tenant` fields. The SQL only
/// differs in how a bound instant is written: the fourth parameter
/// (`$fourth`) and the seventh.
macro_rules! email_queries {
    ($fourth:literal, $seventh:literal) => {
        // The first one keeps every other job from storing a token.
        async fn job_that_reminded(
            &mut self,
            booking: Uuid,
            start: i64,
        ) -> Result<Option<Uuid>, StorageError> {
            db(sqlx::query_scalar(concat!(
                "SELECT job_id FROM booking_email_tokens \
                 WHERE tenant_id = $1 AND booking_id = $2 AND purpose = $3 AND start_at = ",
                $fourth,
                " LIMIT 1"
            ))
            .bind(self.tenant)
            .bind(booking)
            .bind(BookingEmail::Reminder.as_str())
            .bind(start)
            .fetch_optional(&mut *self.tx)
            .await)
        }

        async fn job_has_token(&mut self, booking: Uuid, job: Uuid) -> Result<bool, StorageError> {
            let found = db(sqlx::query(
                "SELECT 1 FROM booking_email_tokens \
                 WHERE tenant_id = $1 AND booking_id = $2 AND job_id = $3 LIMIT 1",
            )
            .bind(self.tenant)
            .bind(booking)
            .bind(job)
            .fetch_optional(&mut *self.tx)
            .await)?;
            Ok(found.is_some())
        }

        // By time first: a business sends few emails a day.
        async fn count_limited(
            &mut self,
            address: &str,
            since: i64,
        ) -> Result<i64, StorageError> {
            let [one, two, three] = BookingEmail::LIMITED.map(BookingEmail::as_str);
            db(sqlx::query_scalar(concat!(
                "SELECT COUNT(DISTINCT t.job_id) FROM booking_email_tokens t \
                 JOIN bookings b ON b.tenant_id = t.tenant_id AND b.id = t.booking_id \
                 WHERE t.tenant_id = $1 AND t.created_at > ",
                $fourth,
                " AND t.purpose IN ($3, $5, $6) \
                 AND lower(b.customer_email) = lower($2)"
            ))
            .bind(self.tenant)
            .bind(address)
            .bind(one)
            .bind(since)
            .bind(two)
            .bind(three)
            .fetch_one(&mut *self.tx)
            .await)
        }

        async fn insert_email_token(&mut self, row: &EmailTokenRow) -> Result<(), StorageError> {
            known(
                sqlx::query(concat!(
                    "INSERT INTO booking_email_tokens \
                     (tenant_id, booking_id, purpose, start_at, job_id, token_hash, created_at) \
                     VALUES ($1, $2, $3, ",
                    $fourth,
                    ", $5, $6, ",
                    $seventh,
                    ")"
                ))
                .bind(self.tenant)
                .bind(row.booking)
                .bind(row.purpose)
                .bind(row.start)
                .bind(row.job)
                .bind(&row.token_hash)
                .bind(row.created)
                .execute(&mut *self.tx)
                .await,
            )
        }
    };
}

pub(crate) use email_queries;
