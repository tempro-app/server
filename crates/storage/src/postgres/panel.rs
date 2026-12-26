//! Members, codes and sessions on PostgreSQL.
//!
//! Signing in starts without a tenant. Row-level security opens the tables of
//! codes, sessions and devices only while `app.panel_sign_in` is on, and the
//! members of other tenants only for the email in `app.member_email`. Both are
//! set here and nowhere else, for one transaction at a time.

use sqlx::Row as _;
use tempro_core::StorageError;
use uuid::Uuid;

use super::business::known;
use super::{PgBackend, PgSession};
use crate::error::db;
use crate::ownership_session::{DoneRow, OfferRow, OwnershipSession, ownership_queries};
use crate::panel_session::{
    CodeKey, CodeRow, Ended, MemberRow, PanelSession, SessionRow, panel_queries,
};
use crate::team_session::{TeamSession, team_queries};

macro_rules! at {
    ($parameter:literal) => {
        concat!("to_timestamp(", $parameter, "::bigint)")
    };
}

macro_rules! secs {
    ($column:literal) => {
        concat!("EXTRACT(EPOCH FROM ", $column, ")::bigint")
    };
}

impl PgBackend {
    pub(super) async fn begin_sign_in(&self) -> Result<PgSession, StorageError> {
        let tx = db(self.pool.begin().await)?;
        // The nil tenant owns nothing.
        let mut session = PgSession::scoped(tx, Uuid::nil()).await?;
        db(
            sqlx::query("SELECT set_config('app.panel_sign_in', 'on', true)")
                .execute(&mut *session.tx)
                .await,
        )?;
        Ok(session)
    }
}

/// A row of `tenant_id, id, email, role, staff_id`.
fn member_of(row: &sqlx::postgres::PgRow) -> Result<MemberRow, sqlx::Error> {
    Ok(MemberRow {
        tenant: row.try_get(0)?,
        id: row.try_get(1)?,
        email: row.try_get(2)?,
        role: row.try_get(3)?,
        staff: row.try_get(4)?,
    })
}

impl PanelSession for PgSession {
    async fn enter(&mut self, tenant: Uuid) -> Result<(), StorageError> {
        self.set_tenant(tenant).await
    }

    async fn look_for(&mut self, email: &str) -> Result<(), StorageError> {
        db(
            sqlx::query("SELECT set_config('app.member_email', $1, true)")
                .bind(email)
                .execute(&mut *self.tx)
                .await,
        )
        .map(drop)
    }

    async fn lock_slot(&mut self, slot: &[u8; 32]) -> Result<(), StorageError> {
        // A hash collision only makes two unrelated requests take turns.
        db(
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended(encode($1, 'hex'), 0))")
                .bind(&slot[..])
                .execute(&mut *self.tx)
                .await,
        )
        .map(drop)
    }

    panel_queries!(at, secs, lock: " FOR UPDATE", skip: " FOR UPDATE SKIP LOCKED");
}

impl TeamSession for PgSession {
    team_queries!();
}

impl OwnershipSession for PgSession {
    ownership_queries!(at, secs);
}
