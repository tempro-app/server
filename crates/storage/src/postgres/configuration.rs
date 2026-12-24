//! The version of the configuration and the days off on PostgreSQL.

use sqlx::Row;
use tempro_core::StorageError;
use uuid::Uuid;

use super::PgSession;
use crate::configuration_session::{ConfigurationSession, DayOffRow, configuration_queries};
use crate::error::db;

impl ConfigurationSession for PgSession {
    configuration_queries! {
        // `::text` would depend on the DateStyle of the server.
        first: "to_char(first_day, 'YYYY-MM-DD')",
        last: "to_char(last_day, 'YYYY-MM-DD')",
        date: "::date",
        // The overlap lets the gist index behind the EXCLUDE constraint serve it.
        starts: "tstzrange(start_at, blocked_until, '[)') \
                   && tstzrange(to_timestamp($3::bigint), to_timestamp($4::bigint), '[)') \
                 AND start_at >= to_timestamp($3::bigint)"
    }
}
