//! Members, codes and sessions on SQLite.

use tempro_core::StorageError;
use uuid::Uuid;

use super::SqliteSession;
use super::business::known;
use crate::error::db;
use crate::panel_session::{
    CodeKey, CodeRow, Ended, MemberRow, PanelSession, SessionRow, panel_queries,
};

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
