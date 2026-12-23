//! Emails about a booking on SQLite.

use tempro_core::{BookingEmail, StorageError};
use uuid::Uuid;

use super::SqliteSession;
use super::business::known;
use crate::email_session::{EmailSession, EmailTokenRow, email_queries};
use crate::error::db;

impl EmailSession for SqliteSession {
    // Every connection has a busy timeout, and a write already has the lock.
    async fn limit_lock_wait(&mut self) -> Result<(), StorageError> {
        Ok(())
    }

    email_queries!("$4", "$7");
}
