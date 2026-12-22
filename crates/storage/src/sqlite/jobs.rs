//! The job queue on SQLite. One writer at a time, so nothing to skip.

use sqlx::Row as _;
use tempro_core::StorageError;
use uuid::Uuid;

use super::business::known;
use super::{SqliteBackend, SqliteSession};
use crate::error::{committed, db};
use crate::job_session::{
    ClaimQuery, ClaimedRow, JobBackend, JobRow, JobSession, Settle, claimed_row,
};

/// Due jobs of the kinds in `?1` (a JSON array) at `?2`.
macro_rules! due {
    () => {
        "FROM jobs WHERE failed_at IS NULL AND run_at <= ?2 \
           AND (locked_until IS NULL OR locked_until <= ?2) \
           AND kind IN (SELECT value FROM json_each(?1))"
    };
}

impl JobSession for SqliteSession {
    async fn insert_job(&mut self, job: &JobRow) -> Result<(), StorageError> {
        known(
            sqlx::query(
                "INSERT INTO jobs (id, tenant_id, kind, payload, run_at, max_attempts) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )
            .bind(job.id)
            .bind(self.tenant)
            .bind(&job.kind)
            .bind(&job.payload)
            .bind(job.run_at)
            .bind(job.max_attempts)
            .execute(&mut *self.tx)
            .await,
        )
    }
}

impl JobBackend for SqliteBackend {
    async fn claim_jobs(&self, query: &ClaimQuery) -> Result<Vec<ClaimedRow>, StorageError> {
        let kinds = serde_json::to_string(&query.kinds)
            .map_err(|e| StorageError::InvalidRequest(e.to_string()))?;
        // An idle worker polls all day: look first, without the write lock
        // that every booking needs.
        let due = db(sqlx::query(concat!("SELECT 1 ", due!(), " LIMIT 1"))
            .bind(&kinds)
            .bind(query.now)
            .fetch_optional(&self.pool)
            .await)?;
        if due.is_none() {
            return Ok(Vec::new());
        }
        let mut tx = db(self.pool.begin_with("BEGIN IMMEDIATE").await)?;
        // Expressions read the values from before the update.
        let rows = db(sqlx::query(concat!(
            "UPDATE jobs SET \
               attempts = attempts + (attempts < max_attempts), \
               locked_until = CASE WHEN attempts < max_attempts THEN ?3 END, \
               failed_at = CASE WHEN attempts < max_attempts THEN NULL ELSE ?2 END, \
               last_error = CASE WHEN attempts < max_attempts THEN last_error ELSE ?4 END \
             WHERE id IN (SELECT id ",
            due!(),
            " ORDER BY run_at, id LIMIT ?5) \
             RETURNING id, tenant_id, kind, payload, run_at, attempts, max_attempts, \
                       failed_at IS NOT NULL"
        ))
        .bind(&kinds)
        .bind(query.now)
        .bind(query.leased_until)
        .bind(query.abandoned)
        .bind(query.limit)
        .fetch_all(&mut *tx)
        .await)?;
        let claimed = rows.iter().map(|row| claimed_row!(row)).collect();
        committed(tx.commit().await)?;
        claimed
    }

    async fn settle_job(
        &self,
        id: Uuid,
        attempt: i64,
        settle: Settle,
    ) -> Result<bool, StorageError> {
        macro_rules! held {
            ($statement:literal) => {
                sqlx::query(concat!(
                    $statement,
                    " WHERE id = ?1 AND attempts = ?2 AND locked_until IS NOT NULL"
                ))
                .bind(id)
                .bind(attempt)
            };
        }
        let statement = match settle {
            Settle::Complete => held!("DELETE FROM jobs"),
            Settle::Retry { run_at, error } => {
                held!("UPDATE jobs SET locked_until = NULL, run_at = ?3, last_error = ?4")
                    .bind(run_at)
                    .bind(error)
            }
            Settle::Fail { failed_at, error } => {
                held!("UPDATE jobs SET locked_until = NULL, failed_at = ?3, last_error = ?4")
                    .bind(failed_at)
                    .bind(error)
            }
        };
        let mut tx = db(self.pool.begin_with("BEGIN IMMEDIATE").await)?;
        let done = db(statement.execute(&mut *tx).await)?;
        committed(tx.commit().await)?;
        Ok(done.rows_affected() > 0)
    }
}
