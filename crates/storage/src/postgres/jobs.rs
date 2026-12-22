//! The job queue on PostgreSQL.
//!
//! The worker serves every tenant, which row-level security allows only while
//! `app.job_worker` is on. It is set here and nowhere else, for one
//! transaction at a time.

use sqlx::{Postgres, Row as _, Transaction};
use tempro_core::StorageError;
use uuid::Uuid;

use super::business::known;
use super::{PgBackend, PgSession};
use crate::error::{committed, db};
use crate::job_session::{
    ClaimQuery, ClaimedRow, JobBackend, JobRow, JobSession, Settle, claimed_row,
};

impl PgBackend {
    async fn begin_worker(&self) -> Result<Transaction<'static, Postgres>, StorageError> {
        let mut tx = db(self.pool.begin().await)?;
        db(
            sqlx::query("SELECT set_config('app.job_worker', 'on', true)")
                .execute(&mut *tx)
                .await,
        )?;
        Ok(tx)
    }
}

impl JobSession for PgSession {
    async fn insert_job(&mut self, job: &JobRow) -> Result<(), StorageError> {
        known(
            sqlx::query(
                "INSERT INTO jobs (id, tenant_id, kind, payload, run_at, max_attempts) \
                 VALUES ($1, $2, $3, $4, to_timestamp($5::bigint), $6)",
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

impl JobBackend for PgBackend {
    async fn claim_jobs(&self, query: &ClaimQuery) -> Result<Vec<ClaimedRow>, StorageError> {
        let mut tx = self.begin_worker().await?;
        // `SKIP LOCKED`: rows that another worker is claiming right now are
        // not waited for. Expressions read the values from before the update.
        let rows = db(sqlx::query(
            "WITH due AS ( \
                 SELECT id FROM jobs \
                 WHERE failed_at IS NULL AND run_at <= to_timestamp($2::bigint) \
                   AND (locked_until IS NULL OR locked_until <= to_timestamp($2::bigint)) \
                   AND kind = ANY($1) \
                 ORDER BY run_at, id LIMIT $5 \
                 FOR UPDATE SKIP LOCKED \
             ) \
             UPDATE jobs j SET \
               attempts = CASE WHEN attempts < max_attempts THEN attempts + 1 ELSE attempts END, \
               locked_until = CASE WHEN attempts < max_attempts \
                                   THEN to_timestamp($3::bigint) END, \
               failed_at = CASE WHEN attempts < max_attempts \
                                THEN NULL ELSE to_timestamp($2::bigint) END, \
               last_error = CASE WHEN attempts < max_attempts THEN last_error ELSE $4 END \
             FROM due WHERE j.id = due.id \
             RETURNING j.id, tenant_id, kind, payload, EXTRACT(EPOCH FROM run_at)::bigint, \
                       attempts, max_attempts, failed_at IS NOT NULL",
        )
        .bind(&query.kinds)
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
                    " WHERE id = $1 AND attempts = $2 AND locked_until IS NOT NULL"
                ))
                .bind(id)
                .bind(attempt)
            };
        }
        let statement = match settle {
            Settle::Complete => held!("DELETE FROM jobs"),
            Settle::Retry { run_at, error } => held!(
                "UPDATE jobs SET locked_until = NULL, run_at = to_timestamp($3::bigint), \
                 last_error = $4"
            )
            .bind(run_at)
            .bind(error),
            Settle::Fail { failed_at, error } => held!(
                "UPDATE jobs SET locked_until = NULL, failed_at = to_timestamp($3::bigint), \
                 last_error = $4"
            )
            .bind(failed_at)
            .bind(error),
        };
        let mut tx = self.begin_worker().await?;
        let done = db(statement.execute(&mut *tx).await)?;
        committed(tx.commit().await)?;
        Ok(done.rows_affected() > 0)
    }
}
