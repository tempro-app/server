//! Emails about a booking on PostgreSQL.

use tempro_core::StorageError;

use super::business::known;
use super::{PgSession, limit_lock_wait};
use crate::email_session::{EmailSession, EmailTokenRow, email_queries};
use crate::error::db;

impl EmailSession for PgSession {
    async fn limit_lock_wait(&mut self) -> Result<(), StorageError> {
        limit_lock_wait(&mut self.tx).await
    }

    email_queries!("to_timestamp($4::bigint)");
}
