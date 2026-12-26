//! The session operations behind the transfers of the ownership of a business.
//!
//! The SQL is written once ([`ownership_queries`]), with `$at` and `$secs` as
//! in [`crate::panel_session`].

use std::future::Future;

use tempro_core::StorageError;
use uuid::Uuid;

use crate::session::Session;

/// A row of `ownership_transfers` that is an offer.
pub(crate) struct OfferRow {
    pub(crate) id: Uuid,
    pub(crate) previous_owner: String,
    pub(crate) owner: Uuid,
    pub(crate) recipient: Uuid,
    pub(crate) requested: i64,
    pub(crate) expires: i64,
}

/// A row of `ownership_transfers` that is done. No `Debug`: it holds personal
/// data.
pub(crate) struct DoneRow {
    pub(crate) previous_owner: String,
    pub(crate) previous_email: String,
    pub(crate) new_email: String,
    pub(crate) completed: i64,
}

/// Operations of an open transaction on the transfers of its tenant. The
/// writes of offers come after
/// [`crate::business_session::BusinessSession::lock_config`].
pub(crate) trait OwnershipSession: Session {
    /// The offer, open or not. There is one at most.
    fn offer(&mut self) -> impl Future<Output = Result<Option<OfferRow>, StorageError>> + Send;

    fn insert_offer(
        &mut self,
        row: &OfferRow,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    /// Removes the offer, if there is one.
    fn delete_offer(&mut self) -> impl Future<Output = Result<(), StorageError>> + Send;

    /// A transfer that is done.
    fn done_transfer(
        &mut self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<DoneRow>, StorageError>> + Send;

    fn insert_done_transfer(
        &mut self,
        id: Uuid,
        row: &DoneRow,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    /// Whether a job of one of `kinds` with this `payload` is neither done nor
    /// given up.
    fn has_unfinished(
        &mut self,
        kinds: [&str; 2],
        payload: &str,
    ) -> impl Future<Output = Result<bool, StorageError>> + Send;

    /// Removes a transfer that is done, never an offer.
    fn delete_done_transfer(
        &mut self,
        id: Uuid,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
}

/// The methods of [`OwnershipSession`]. Needs `tx` and `tenant` fields.
macro_rules! ownership_queries {
    ($at:ident, $secs:ident) => {
        async fn offer(&mut self) -> Result<Option<OfferRow>, StorageError> {
            let row = db(sqlx::query(concat!(
                "SELECT id, previous_owner, owner_id, recipient_id, ",
                $secs!("requested_at"),
                ", ",
                $secs!("expires_at"),
                " FROM ownership_transfers WHERE tenant_id = $1 AND completed_at IS NULL"
            ))
            .bind(self.tenant)
            .fetch_optional(&mut *self.tx)
            .await)?;
            row.map(|row| {
                Ok(OfferRow {
                    id: db(row.try_get(0))?,
                    previous_owner: db(row.try_get(1))?,
                    owner: db(row.try_get(2))?,
                    recipient: db(row.try_get(3))?,
                    requested: db(row.try_get(4))?,
                    expires: db(row.try_get(5))?,
                })
            })
            .transpose()
        }

        async fn insert_offer(&mut self, row: &OfferRow) -> Result<(), StorageError> {
            db(sqlx::query(concat!(
                "INSERT INTO ownership_transfers (tenant_id, id, previous_owner, owner_id, \
                 recipient_id, requested_at, expires_at) VALUES ($1, $2, $3, $4, $5, ",
                $at!("$6"),
                ", ",
                $at!("$7"),
                ")"
            ))
            .bind(self.tenant)
            .bind(row.id)
            .bind(&row.previous_owner)
            .bind(row.owner)
            .bind(row.recipient)
            .bind(row.requested)
            .bind(row.expires)
            .execute(&mut *self.tx)
            .await)
            .map(drop)
        }

        async fn delete_offer(&mut self) -> Result<(), StorageError> {
            db(sqlx::query(
                "DELETE FROM ownership_transfers WHERE tenant_id = $1 AND completed_at IS NULL",
            )
            .bind(self.tenant)
            .execute(&mut *self.tx)
            .await)
            .map(drop)
        }

        async fn done_transfer(&mut self, id: Uuid) -> Result<Option<DoneRow>, StorageError> {
            let row = db(sqlx::query(concat!(
                "SELECT previous_owner, previous_email, new_email, ",
                $secs!("completed_at"),
                " FROM ownership_transfers \
                 WHERE tenant_id = $1 AND id = $2 AND completed_at IS NOT NULL"
            ))
            .bind(self.tenant)
            .bind(id)
            .fetch_optional(&mut *self.tx)
            .await)?;
            row.map(|row| {
                Ok(DoneRow {
                    previous_owner: db(row.try_get(0))?,
                    previous_email: db(row.try_get(1))?,
                    new_email: db(row.try_get(2))?,
                    completed: db(row.try_get(3))?,
                })
            })
            .transpose()
        }

        async fn insert_done_transfer(
            &mut self,
            id: Uuid,
            row: &DoneRow,
        ) -> Result<(), StorageError> {
            db(sqlx::query(concat!(
                "INSERT INTO ownership_transfers (tenant_id, id, previous_owner, \
                 previous_email, new_email, completed_at) VALUES ($1, $2, $3, $4, $5, ",
                $at!("$6"),
                ")"
            ))
            .bind(self.tenant)
            .bind(id)
            .bind(&row.previous_owner)
            .bind(&row.previous_email)
            .bind(&row.new_email)
            .bind(row.completed)
            .execute(&mut *self.tx)
            .await)
            .map(drop)
        }

        async fn has_unfinished(
            &mut self,
            [one, other]: [&str; 2],
            payload: &str,
        ) -> Result<bool, StorageError> {
            db(sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM jobs WHERE tenant_id = $1 \
                 AND kind IN ($2, $3) AND payload = $4 AND failed_at IS NULL)",
            )
            .bind(self.tenant)
            .bind(one)
            .bind(other)
            .bind(payload)
            .fetch_one(&mut *self.tx)
            .await)
        }

        async fn delete_done_transfer(&mut self, id: Uuid) -> Result<(), StorageError> {
            db(sqlx::query(
                "DELETE FROM ownership_transfers \
                 WHERE tenant_id = $1 AND id = $2 AND completed_at IS NOT NULL",
            )
            .bind(self.tenant)
            .bind(id)
            .execute(&mut *self.tx)
            .await)
            .map(drop)
        }
    };
}

pub(crate) use ownership_queries;
