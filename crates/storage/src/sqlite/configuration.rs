//! The version of the configuration and the days off on SQLite.

use sqlx::Row;
use tempro_core::StorageError;
use uuid::Uuid;

use super::SqliteSession;
use crate::configuration_session::{ConfigurationSession, DayOffRow, configuration_queries};
use crate::error::db;

impl ConfigurationSession for SqliteSession {
    configuration_queries! {
        first: "first_day",
        last: "last_day",
        date: "",
        starts: "start_at >= $3 AND start_at < $4"
    }
}
