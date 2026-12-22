//! The port of the job queue.

use core::future::Future;
use core::num::NonZeroUsize;

use jiff::Timestamp;

use super::StorageError;
use crate::ids::TenantId;
use crate::job::{ClaimedJob, JobClaim, JobErrorCode, JobKind, NewJob};

/// Which jobs a worker takes, and until when it holds them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimRequest {
    /// The kinds the caller handles. Others stay untouched: during a switch
    /// between two versions, the old one must not take what it cannot do.
    pub kinds: Vec<JobKind>,
    /// At most this many jobs.
    pub limit: NonZeroUsize,
    /// The current instant.
    pub now: Timestamp,
    /// When others may take them again, rounded up to a whole second.
    pub leased_until: Timestamp,
}

/// The result of [`JobQueue::claim`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClaimedJobs {
    /// The jobs to run, ordered by due time and then id.
    pub jobs: Vec<ClaimedJob>,
    /// Jobs whose last allowed attempt never reported back. They were not
    /// claimed but marked as failed with [`JobErrorCode::LEASE_EXPIRED`].
    /// They count for the limit.
    pub abandoned: Vec<ClaimedJob>,
}

/// Whether the outcome of an attempt was stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum Settlement {
    /// It was.
    Applied,
    /// It was not: this attempt no longer holds the job. Its lease ended and
    /// the job was taken or given up, or it was settled before.
    LeaseLost,
}

/// Jobs stored in the database.
///
/// # Contract
///
/// - A job runs **at least once**: it is deleted only by
///   [`JobQueue::complete`], so a worker that dies after doing the work and
///   before that call leaves it to be done again, unless that was its last
///   attempt: then the next claim marks it as failed.
/// - One attempt holds a job at a time, from the claim until its lease ends.
///   Claiming counts the attempt, before anything runs: also when the answer
///   of the claim is lost and nothing ever runs.
/// - The outcome of an attempt is accepted only from the attempt that holds
///   the job ([`JobClaim`]).
/// - Failed jobs are kept, never claimed again.
///
/// Commands store their jobs through [`super::BookRequest::jobs`] and the
/// like, in their own transaction.
pub trait JobQueue: Send + Sync {
    /// Stores jobs of `tenant`, all or none.
    ///
    /// # Errors
    /// [`StorageError::NotFound`] for an unknown tenant, or a backend failure
    /// (for example a repeated id).
    fn enqueue(
        &self,
        tenant: TenantId,
        jobs: Vec<NewJob>,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    /// Takes due jobs of every tenant: those of the given kinds, not failed,
    /// whose time has come and that nobody holds.
    ///
    /// # Errors
    /// A backend failure. After [`StorageError::OutcomeUnknown`] the jobs may
    /// stay held, with the attempt counted, until the lease ends. The same
    /// holds for a call dropped before it answered.
    fn claim(
        &self,
        request: ClaimRequest,
    ) -> impl Future<Output = Result<ClaimedJobs, StorageError>> + Send;

    /// The work is done: deletes the job.
    ///
    /// # Errors
    /// A backend failure.
    fn complete(
        &self,
        claim: JobClaim,
    ) -> impl Future<Output = Result<Settlement, StorageError>> + Send;

    /// The attempt failed: frees the job to run again from `run_at`. Use
    /// [`JobQueue::fail`] after the last attempt.
    ///
    /// # Errors
    /// A backend failure.
    fn retry(
        &self,
        claim: JobClaim,
        run_at: Timestamp,
        error: JobErrorCode,
    ) -> impl Future<Output = Result<Settlement, StorageError>> + Send;

    /// Gives the job up, keeping it with the error.
    ///
    /// # Errors
    /// A backend failure.
    fn fail(
        &self,
        claim: JobClaim,
        now: Timestamp,
        error: JobErrorCode,
    ) -> impl Future<Output = Result<Settlement, StorageError>> + Send;
}
