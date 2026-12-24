//! The session operations behind the members of a business, as its panel
//! manages them. The SQL is the same on both databases.

use std::future::Future;

use tempro_core::StorageError;
use uuid::Uuid;

use crate::panel_session::MemberRow;
use crate::session::Session;

/// Operations of an open transaction on the members of its tenant. The writes
/// come after [`crate::business_session::BusinessSession::lock_config`].
pub(crate) trait TeamSession: Session {
    /// Every member, in any order.
    fn members(&mut self) -> impl Future<Output = Result<Vec<MemberRow>, StorageError>> + Send;

    /// Replaces the role and the professional of a member.
    fn update_member(
        &mut self,
        id: Uuid,
        role: &str,
        staff: Option<Uuid>,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    fn delete_member(&mut self, id: Uuid) -> impl Future<Output = Result<(), StorageError>> + Send;
}

/// The methods of [`TeamSession`]. Needs `tx` and `tenant` fields.
macro_rules! team_queries {
    () => {
        async fn members(&mut self) -> Result<Vec<MemberRow>, StorageError> {
            let rows = db(sqlx::query(
                "SELECT tenant_id, id, email, role, staff_id FROM members WHERE tenant_id = $1",
            )
            .bind(self.tenant)
            .fetch_all(&mut *self.tx)
            .await)?;
            rows.iter().map(|row| db(member_of(row))).collect()
        }

        async fn update_member(
            &mut self,
            id: Uuid,
            role: &str,
            staff: Option<Uuid>,
        ) -> Result<(), StorageError> {
            db(sqlx::query(
                "UPDATE members SET role = $3, staff_id = $4 WHERE tenant_id = $1 AND id = $2",
            )
            .bind(self.tenant)
            .bind(id)
            .bind(role)
            .bind(staff)
            .execute(&mut *self.tx)
            .await)
            .map(drop)
        }

        async fn delete_member(&mut self, id: Uuid) -> Result<(), StorageError> {
            db(
                sqlx::query("DELETE FROM members WHERE tenant_id = $1 AND id = $2")
                    .bind(self.tenant)
                    .bind(id)
                    .execute(&mut *self.tx)
                    .await,
            )
            .map(drop)
        }
    };
}

pub(crate) use team_queries;
