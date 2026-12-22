//! Business configuration and bookings on PostgreSQL.

use sqlx::Row;
use sqlx::postgres::PgQueryResult;
use tempro_core::StorageError;
use uuid::Uuid;

use super::{PgSession, entry_columns, entry_of};
use crate::business_session::{
    BookingKey, BookingRow, BusinessSession, IntervalRow, ServiceRow, SettingsRow, StaffRow,
    shared_queries,
};
use crate::error::{FOREIGN_KEY_VIOLATION, backend, db, sqlstate};
use crate::session::{EntryRow, KeyClaim, StoredKey};

/// A write whose foreign keys must exist.
pub(super) fn known(result: Result<PgQueryResult, sqlx::Error>) -> Result<(), StorageError> {
    match result {
        Ok(_) => Ok(()),
        Err(e) if sqlstate(&e).as_deref() == Some(FOREIGN_KEY_VIOLATION) => {
            Err(StorageError::NotFound)
        }
        Err(e) => Err(backend(&e)),
    }
}

/// First key of the advisory locks on a tenant's configuration. The two-key
/// form never collides with the one-key form used for phones.
const CONFIG_LOCK: i32 = 727_275;

impl BusinessSession for PgSession {
    async fn lock_config(&mut self) -> Result<(), StorageError> {
        db(
            sqlx::query("SELECT pg_advisory_xact_lock($1, hashtext($2))")
                .bind(CONFIG_LOCK)
                .bind(self.tenant.to_string())
                .execute(&mut *self.tx)
                .await,
        )?;
        Ok(())
    }

    async fn lock_phone(&mut self, phone: &str) -> Result<(), StorageError> {
        // A hash collision only makes two unrelated bookings take turns.
        db(
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
                .bind(format!("{}:{phone}", self.tenant))
                .execute(&mut *self.tx)
                .await,
        )?;
        Ok(())
    }

    async fn count_future_bookings(&mut self, phone: &str, now: i64) -> Result<i64, StorageError> {
        db(sqlx::query_scalar(
            "SELECT count(*) FROM bookings b \
             JOIN agenda_entries e ON e.tenant_id = b.tenant_id AND e.booking_id = b.id \
             WHERE b.tenant_id = $1 AND b.customer_phone = $2 \
               AND e.status = 'active' AND e.start_at > to_timestamp($3::bigint)",
        )
        .bind(self.tenant)
        .bind(phone)
        .bind(now)
        .fetch_one(&mut *self.tx)
        .await)
    }

    async fn find_booking_entry(
        &mut self,
        booking: Uuid,
    ) -> Result<Option<EntryRow>, StorageError> {
        let row = db(sqlx::query(concat!(
            "SELECT ",
            entry_columns!(),
            " FROM agenda_entries WHERE tenant_id = $1 AND booking_id = $2 \
             ORDER BY start_at, id LIMIT 1"
        ))
        .bind(self.tenant)
        .bind(booking)
        .fetch_optional(&mut *self.tx)
        .await)?;
        row.as_ref().map(entry_of).transpose()
    }

    async fn find_key(&mut self, claim: &KeyClaim) -> Result<Option<StoredKey>, StorageError> {
        let row = db(sqlx::query(
            "SELECT payload_hash, response FROM idempotency_keys \
             WHERE tenant_id = $1 AND operation = $2 AND caller = $3 AND idempotency_key = $4 \
               AND expires_at > to_timestamp($5::bigint)",
        )
        .bind(self.tenant)
        .bind(claim.operation)
        .bind(&claim.caller)
        .bind(claim.key)
        .bind(claim.now)
        .fetch_optional(&mut *self.tx)
        .await)?;
        row.map(|r| {
            Ok(StoredKey {
                payload_hash: db(r.try_get(0))?,
                response: db(r.try_get(1))?,
            })
        })
        .transpose()
    }

    shared_queries!();
}
