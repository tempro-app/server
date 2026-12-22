//! Jobs: requests, and raw reads of the queue that bypass the port.

use std::num::{NonZeroU32, NonZeroUsize};

use jiff::Timestamp;
use sqlx::Row as _;
use tempro_core::{ClaimRequest, JobId, JobKind, JobPayload, NewJob, TenantId};
use tempro_storage::{PostgresStore, SqliteStore};
use uuid::Uuid;

use super::{mins, now};

pub const GREET: JobKind = JobKind::from_static("test.greet");
pub const OTHER: JobKind = JobKind::from_static("test.other");

/// A row of `jobs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredJob {
    pub id: JobId,
    pub kind: String,
    pub payload: String,
    pub run_at: i64,
    pub attempts: i64,
    pub locked_until: Option<i64>,
    pub failed_at: Option<i64>,
    pub last_error: Option<String>,
}

/// Raw access to the queue.
pub trait JobProbe: Sized {
    /// Every job of the tenant, by due time and id.
    fn stored_jobs(&self, tenant: TenantId) -> impl Future<Output = Vec<StoredJob>> + Send;
    /// Closes the store and opens the same database again.
    fn reopen(self) -> impl Future<Output = Self> + Send;
}

/// A job of kind [`GREET`] due at `run_at`, with three attempts.
pub fn job(run_at: Timestamp) -> NewJob {
    let id = Uuid::new_v4();
    NewJob {
        id: JobId::new(id),
        kind: GREET,
        payload: JobPayload::of_ids(&[("booking_id", id)]).expect("payload"),
        run_at,
        max_attempts: NonZeroU32::new(3).expect("positive"),
    }
}

/// Up to `limit` jobs of kind [`GREET`] at `at`, held for one minute.
pub fn claim_at(at: Timestamp, limit: usize) -> ClaimRequest {
    ClaimRequest {
        kinds: vec![GREET],
        limit: NonZeroUsize::new(limit).expect("positive"),
        now: at,
        leased_until: at + mins(1),
    }
}

/// [`claim_at`] the usual instant.
pub fn claim(limit: usize) -> ClaimRequest {
    claim_at(now(), limit)
}

macro_rules! stored_job {
    ($row:expr) => {
        StoredJob {
            id: JobId::new($row.get(0)),
            kind: $row.get(1),
            payload: $row.get(2),
            run_at: $row.get(3),
            attempts: $row.get(4),
            locked_until: $row.get(5),
            failed_at: $row.get(6),
            last_error: $row.get(7),
        }
    };
}

impl JobProbe for SqliteStore {
    async fn stored_jobs(&self, tenant: TenantId) -> Vec<StoredJob> {
        sqlx::query(
            "SELECT id, kind, payload, run_at, attempts, locked_until, failed_at, last_error \
             FROM jobs WHERE tenant_id = ?1 ORDER BY run_at, id",
        )
        .bind(tenant.as_uuid())
        .fetch_all(self.pool())
        .await
        .expect("jobs")
        .iter()
        .map(|row| stored_job!(row))
        .collect()
    }

    async fn reopen(self) -> Self {
        let options = self.pool().connect_options().as_ref().clone();
        self.close().await;
        Self::connect_with(options, 10).await.expect("reopen")
    }
}

impl JobProbe for PostgresStore {
    async fn stored_jobs(&self, tenant: TenantId) -> Vec<StoredJob> {
        let mut tx = self.pool().begin().await.expect("tx");
        sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
            .bind(tenant.as_uuid().to_string())
            .execute(&mut *tx)
            .await
            .expect("tenant");
        let rows = sqlx::query(
            "SELECT id, kind, payload, EXTRACT(EPOCH FROM run_at)::bigint, attempts, \
                    EXTRACT(EPOCH FROM locked_until)::bigint, \
                    EXTRACT(EPOCH FROM failed_at)::bigint, last_error \
             FROM jobs ORDER BY run_at, id",
        )
        .fetch_all(&mut *tx)
        .await
        .expect("jobs");
        rows.iter().map(|row| stored_job!(row)).collect()
    }

    async fn reopen(self) -> Self {
        let options = self.pool().connect_options().as_ref().clone();
        self.close().await;
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(20)
            .connect_with(options)
            .await;
        Self::from_pool(pool.expect("reopen"))
    }
}
