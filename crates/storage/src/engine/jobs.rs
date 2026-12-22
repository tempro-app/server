//! The job queue over any backend.

use jiff::Timestamp;
use tempro_core::{
    ClaimRequest, ClaimedJob, ClaimedJobs, JobClaim, JobErrorCode, JobId, JobKind, JobPayload,
    NewJob, Settlement, StorageError, TenantId,
};

use super::{Engine, Step, conclude, corrupt, instant};
use crate::job_session::{ClaimQuery, ClaimedRow, JobBackend, JobRow, JobSession, Settle};
use crate::session::Backend;

/// Rounded up: neither the start of a job nor the end of a lease may come
/// early because storage keeps whole seconds.
fn ceil_second(at: Timestamp) -> i64 {
    let part = i64::from(at.subsec_nanosecond() > 0);
    (at.as_second() + part).min(Timestamp::MAX.as_second())
}

/// Stores the jobs of a command in its transaction.
pub(super) async fn insert_jobs<S: JobSession>(
    session: &mut S,
    jobs: &[NewJob],
) -> Result<(), StorageError> {
    for job in jobs {
        let row = JobRow {
            id: job.id.as_uuid(),
            kind: job.kind.as_str().to_owned(),
            payload: job.payload.as_json().to_owned(),
            run_at: ceil_second(job.run_at),
            max_attempts: i64::from(job.max_attempts.get()),
        };
        session.insert_job(&row).await?;
    }
    Ok(())
}

fn count(raw: i64) -> Result<u32, StorageError> {
    u32::try_from(raw).map_err(|_| corrupt("number of attempts out of range"))
}

fn job_of(row: ClaimedRow) -> Result<ClaimedJob, StorageError> {
    Ok(ClaimedJob {
        id: JobId::new(row.id),
        tenant: TenantId::new(row.tenant),
        kind: JobKind::parse(row.kind).map_err(|e| corrupt(e.to_string()))?,
        payload: JobPayload::from_stored(row.payload),
        run_at: instant(row.run_at)?,
        attempt: count(row.attempts)?,
        max_attempts: count(row.max_attempts)?,
    })
}

impl<B: Backend + JobBackend> Engine<B> {
    pub(crate) async fn enqueue(
        &self,
        tenant: TenantId,
        jobs: &[NewJob],
    ) -> Result<(), StorageError> {
        if jobs.is_empty() {
            return Ok(());
        }
        let mut session = self.backend.begin(tenant.as_uuid(), true).await?;
        let result = insert_jobs(&mut session, jobs).await.map(Step::Commit);
        conclude(session, result).await
    }

    pub(crate) async fn claim(&self, request: &ClaimRequest) -> Result<ClaimedJobs, StorageError> {
        let mut claimed = ClaimedJobs::default();
        if request.kinds.is_empty() {
            return Ok(claimed);
        }
        let query = ClaimQuery {
            kinds: request.kinds.iter().map(ToString::to_string).collect(),
            limit: i64::try_from(request.limit.get()).unwrap_or(i64::MAX),
            now: request.now.as_second(),
            leased_until: ceil_second(request.leased_until),
            abandoned: JobErrorCode::LEASE_EXPIRED.as_str(),
        };
        let mut rows = self.backend.claim_jobs(&query).await?;
        rows.sort_by_key(|row| (row.run_at, row.id));
        for row in rows {
            let list = if row.abandoned {
                &mut claimed.abandoned
            } else {
                &mut claimed.jobs
            };
            list.push(job_of(row)?);
        }
        Ok(claimed)
    }

    pub(crate) async fn complete(&self, claim: JobClaim) -> Result<Settlement, StorageError> {
        self.settle(claim, Settle::Complete).await
    }

    pub(crate) async fn retry(
        &self,
        claim: JobClaim,
        run_at: Timestamp,
        error: JobErrorCode,
    ) -> Result<Settlement, StorageError> {
        let settle = Settle::Retry {
            run_at: ceil_second(run_at),
            error: error.as_str(),
        };
        self.settle(claim, settle).await
    }

    pub(crate) async fn fail(
        &self,
        claim: JobClaim,
        now: Timestamp,
        error: JobErrorCode,
    ) -> Result<Settlement, StorageError> {
        let settle = Settle::Fail {
            failed_at: now.as_second(),
            error: error.as_str(),
        };
        self.settle(claim, settle).await
    }

    async fn settle(&self, claim: JobClaim, settle: Settle) -> Result<Settlement, StorageError> {
        let attempt = i64::from(claim.attempt);
        let held = self
            .backend
            .settle_job(claim.id.as_uuid(), attempt, settle)
            .await?;
        Ok(if held {
            Settlement::Applied
        } else {
            Settlement::LeaseLost
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seconds_are_rounded_up_within_the_range() {
        let at = |nanos| Timestamp::new(10, nanos).expect("valid");
        assert_eq!(ceil_second(at(0)), 10);
        assert_eq!(ceil_second(at(1)), 11);
        assert_eq!(ceil_second(Timestamp::MAX), Timestamp::MAX.as_second());
    }

    #[test]
    fn an_impossible_number_of_attempts_is_corrupt() {
        assert_eq!(count(3), Ok(3));
        assert!(matches!(count(-1), Err(StorageError::Corrupt(_))));
    }
}
