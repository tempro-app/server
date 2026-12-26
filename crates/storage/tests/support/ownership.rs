//! Transfers of the ownership, and raw reads that bypass the port.

use jiff::Timestamp;
use tempro_core::{
    AcceptOwnership, ForgetTransfer, HandOverOwnership, JobId, NewJob, OfferOwnership,
    OwnershipEmail, OwnershipNoticeRequest, OwnershipOffer, PreviousOwner, TenantId, TransferId,
    UserId, handover_jobs, offer_jobs,
};
use tempro_storage::{PostgresStore, SqliteStore};
use uuid::Uuid;

use super::panel::email;
use super::team::Staffed;

fn job() -> JobId {
    JobId::new(Uuid::new_v4())
}

/// The jobs of a transfer that is done.
pub fn notices(transfer: TransferId, now: Timestamp) -> Vec<NewJob> {
    handover_jobs([job(), job(), job()], transfer, now).expect("jobs")
}

/// The owner, who has just signed in, offers the ownership to `recipient`, with
/// emails.
pub fn offers(s: &Staffed, recipient: UserId, now: Timestamp) -> OfferOwnership {
    let id = TransferId::new(Uuid::new_v4());
    OfferOwnership {
        tenant: s.tenant,
        offer: OwnershipOffer::new(id, s.owner, recipient, PreviousOwner::Admin, now),
        signed_in: now,
        now,
        jobs: offer_jobs([job(), job()], id, now).expect("jobs"),
    }
}

/// The same, and the owner leaves.
pub fn offers_and_leaves(s: &Staffed, recipient: UserId, now: Timestamp) -> OfferOwnership {
    let mut request = offers(s, recipient, now);
    request.offer.previous_owner = PreviousOwner::Leaves;
    request
}

/// `actor`, who has just signed in, accepts, with emails.
pub fn accepts(
    tenant: TenantId,
    actor: UserId,
    transfer: TransferId,
    now: Timestamp,
) -> AcceptOwnership {
    AcceptOwnership {
        tenant,
        actor,
        transfer,
        signed_in: now,
        now,
        jobs: notices(transfer, now),
    }
}

/// Whoever runs the server hands the business over, with emails.
pub fn hands_over(
    tenant: TenantId,
    address: &str,
    previous_owner: PreviousOwner,
    now: Timestamp,
) -> HandOverOwnership {
    let transfer = TransferId::new(Uuid::new_v4());
    HandOverOwnership {
        tenant,
        transfer,
        email: email(address),
        member: UserId::new(Uuid::new_v4()),
        previous_owner,
        now,
        jobs: notices(transfer, now),
    }
}

/// Forgets the transfer, or leaves a job for later.
pub fn forgets(tenant: TenantId, transfer: TransferId, now: Timestamp) -> ForgetTransfer {
    ForgetTransfer {
        tenant,
        transfer,
        next: job(),
        now,
    }
}

pub fn notice(
    tenant: TenantId,
    transfer: TransferId,
    email: OwnershipEmail,
    now: Timestamp,
) -> OwnershipNoticeRequest {
    OwnershipNoticeRequest {
        tenant,
        transfer,
        email,
        now,
    }
}

/// Raw access to the transfers.
pub trait TransferProbe {
    /// The rows of the tenant: offers, and transfers that are done.
    fn transfer_rows(&self, tenant: TenantId) -> impl Future<Output = (i64, i64)> + Send;
}

const COUNT: &str = "SELECT count(*) - count(completed_at), count(completed_at) \
    FROM ownership_transfers WHERE tenant_id = $1";

impl TransferProbe for SqliteStore {
    async fn transfer_rows(&self, tenant: TenantId) -> (i64, i64) {
        let count = sqlx::query_as(COUNT).bind(tenant.as_uuid());
        count.fetch_one(self.pool()).await.expect("count")
    }
}

impl TransferProbe for PostgresStore {
    async fn transfer_rows(&self, tenant: TenantId) -> (i64, i64) {
        let mut tx = self.pool().begin().await.expect("tx");
        sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
            .bind(tenant.as_uuid().to_string())
            .execute(&mut *tx)
            .await
            .expect("tenant");
        let count = sqlx::query_as(COUNT).bind(tenant.as_uuid());
        count.fetch_one(&mut *tx).await.expect("count")
    }
}
