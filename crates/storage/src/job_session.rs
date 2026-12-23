//! The database operations behind the job queue.
//!
//! Storing a job belongs to the transaction of a tenant ([`JobSession`]).
//! Taking and settling jobs is the work of the worker, which serves every
//! tenant, so it does not go through a session ([`JobBackend`]). Instants are
//! whole seconds since the Unix epoch, as in [`crate::session`].

use std::future::Future;

use tempro_core::StorageError;
use uuid::Uuid;

/// A job to insert. No `Debug`: payloads are never shown.
pub(crate) struct JobRow {
    pub(crate) id: Uuid,
    pub(crate) kind: String,
    pub(crate) payload: String,
    pub(crate) run_at: i64,
    pub(crate) max_attempts: i64,
}

/// What a claim asks for.
#[derive(Debug)]
pub(crate) struct ClaimQuery {
    pub(crate) kinds: Vec<String>,
    pub(crate) limit: i64,
    pub(crate) now: i64,
    pub(crate) leased_until: i64,
    /// Stored in the jobs without attempts left.
    pub(crate) abandoned: &'static str,
}

/// A job after the claim. No `Debug`: payloads are never shown.
pub(crate) struct ClaimedRow {
    pub(crate) id: Uuid,
    pub(crate) tenant: Uuid,
    pub(crate) kind: String,
    pub(crate) payload: String,
    pub(crate) run_at: i64,
    pub(crate) attempts: i64,
    pub(crate) max_attempts: i64,
    /// It had no attempts left and was marked as failed instead.
    pub(crate) abandoned: bool,
}

/// How an attempt ended.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Settle {
    Complete,
    Retry { run_at: i64, error: &'static str },
    Fail { failed_at: i64, error: &'static str },
}

/// Jobs inside the transaction of a tenant.
pub(crate) trait JobSession: Send {
    fn insert_job(&mut self, job: &JobRow)
    -> impl Future<Output = Result<(), StorageError>> + Send;
}

/// The operations of the worker, one transaction each.
pub(crate) trait JobBackend: Send + Sync {
    /// Takes due jobs, in any order.
    fn claim_jobs(
        &self,
        query: &ClaimQuery,
    ) -> impl Future<Output = Result<Vec<ClaimedRow>, StorageError>> + Send;

    /// Ends the attempt that holds the job. Returns whether it held it.
    fn settle_job(
        &self,
        id: Uuid,
        attempt: i64,
        settle: Settle,
    ) -> impl Future<Output = Result<bool, StorageError>> + Send;
}

/// Reads the columns of a [`ClaimedRow`] in the order of the claim.
macro_rules! claimed_row {
    ($row:expr) => {
        Ok(ClaimedRow {
            id: db($row.try_get(0))?,
            tenant: db($row.try_get(1))?,
            kind: db($row.try_get(2))?,
            payload: db($row.try_get(3))?,
            run_at: db($row.try_get(4))?,
            attempts: db($row.try_get(5))?,
            max_attempts: db($row.try_get(6))?,
            abandoned: db($row.try_get(7))?,
        })
    };
}

pub(crate) use claimed_row;
