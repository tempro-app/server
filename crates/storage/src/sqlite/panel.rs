//! Members, codes and sessions on SQLite.

use sqlx::Row as _;
use tempro_core::StorageError;
use uuid::Uuid;

use super::SqliteSession;
use super::business::known;
use crate::error::db;
use crate::ownership_session::{DoneRow, OfferRow, OwnershipSession, ownership_queries};
use crate::panel_session::{
    CodeKey, CodeRow, Ended, MemberRow, PanelSession, SessionRow, panel_queries,
};
use crate::team_session::{TeamSession, team_queries};

macro_rules! at {
    ($parameter:literal) => {
        $parameter
    };
}

macro_rules! secs {
    ($column:literal) => {
        $column
    };
}

/// A row of `tenant_id, id, email, role, staff_id`.
fn member_of(row: &sqlx::sqlite::SqliteRow) -> Result<MemberRow, sqlx::Error> {
    Ok(MemberRow {
        tenant: row.try_get(0)?,
        id: row.try_get(1)?,
        email: row.try_get(2)?,
        role: row.try_get(3)?,
        staff: row.try_get(4)?,
    })
}

impl PanelSession for SqliteSession {
    async fn enter(&mut self, tenant: Uuid) -> Result<(), StorageError> {
        self.tenant = tenant;
        Ok(())
    }

    // There is no row-level security to satisfy, and a single writer.
    async fn look_for(&mut self, _email: &str) -> Result<(), StorageError> {
        Ok(())
    }

    async fn lock_slot(&mut self, _slot: &[u8; 32]) -> Result<(), StorageError> {
        Ok(())
    }

    panel_queries!(at, secs, lock: "", skip: "");
}

impl TeamSession for SqliteSession {
    team_queries!();
}

impl OwnershipSession for SqliteSession {
    ownership_queries!(at, secs);
}
