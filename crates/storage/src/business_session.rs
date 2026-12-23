//! The session operations behind the business configuration and the bookings.
//!
//! These tables hold only types both databases bind and decode alike, and
//! SQLite accepts `$1` placeholders, so most of the SQL is written once here
//! ([`shared_queries`]); what differs (locks, instants) stays in each adapter.

use std::future::Future;

use tempro_core::StorageError;
use uuid::Uuid;

use crate::session::{EntryRow, KeyClaim, Session, StoredKey};

/// `business_settings` joined with the slug.
#[derive(Debug)]
pub(crate) struct SettingsRow {
    pub(crate) slug: String,
    pub(crate) name: String,
    pub(crate) time_zone: String,
    pub(crate) currency: String,
    pub(crate) locale: String,
    pub(crate) slot_step: i64,
    pub(crate) buffer_policy: String,
    pub(crate) min_advance: i64,
    pub(crate) max_advance: i64,
    pub(crate) min_notice: i64,
    pub(crate) max_active_per_phone: i64,
    pub(crate) email_confirmation: bool,
    pub(crate) email_rescheduled: bool,
    pub(crate) email_cancelled: bool,
    pub(crate) email_reminder_hours: Option<i64>,
}

/// One interval of a weekly schedule: ISO weekday and minutes of the day.
#[derive(Debug, Clone, Copy)]
pub(crate) struct IntervalRow {
    pub(crate) weekday: i64,
    pub(crate) start: i64,
    pub(crate) end: i64,
}

/// One row of `services`.
#[derive(Debug)]
pub(crate) struct ServiceRow {
    pub(crate) id: Uuid,
    pub(crate) name: String,
    pub(crate) duration: i64,
    pub(crate) buffer: i64,
    pub(crate) price_minor: i64,
    pub(crate) active: bool,
}

/// One row of `staff`.
#[derive(Debug)]
pub(crate) struct StaffRow {
    pub(crate) id: Uuid,
    /// `None` until the professional is configured.
    pub(crate) name: Option<String>,
    pub(crate) active: bool,
    pub(crate) config_version: i64,
}

/// One row of `bookings`. No `Debug`: it holds personal data.
pub(crate) struct BookingRow {
    pub(crate) id: Uuid,
    pub(crate) service: Uuid,
    pub(crate) service_name: String,
    pub(crate) price_minor: i64,
    pub(crate) currency: String,
    pub(crate) customer_name: String,
    pub(crate) customer_phone: String,
    pub(crate) customer_email: Option<String>,
    pub(crate) source: String,
    pub(crate) manage_token_hash: Vec<u8>,
}

/// How a booking is looked up.
#[derive(Debug, Clone, Copy)]
pub(crate) enum BookingKey {
    Id(Uuid),
    /// SHA-256 of a manage token: the first one or that of an email.
    Token([u8; 32]),
}

/// Configuration and booking operations of an open transaction.
pub(crate) trait BusinessSession: Session {
    /// Serializes the configuration writes of the tenant until the end of the
    /// transaction. Taken before any staff lock; bookings never take it.
    fn lock_config(&mut self) -> impl Future<Output = Result<(), StorageError>> + Send;

    /// Serializes the bookings of one phone of the tenant until the end of
    /// the transaction. Nothing else is locked after it.
    fn lock_phone(&mut self, phone: &str) -> impl Future<Output = Result<(), StorageError>> + Send;

    /// Active appointments of the phone starting after `now`.
    fn count_future_bookings(
        &mut self,
        phone: &str,
        now: i64,
    ) -> impl Future<Output = Result<i64, StorageError>> + Send;

    /// The (first) appointment of a booking.
    fn find_booking_entry(
        &mut self,
        booking: Uuid,
    ) -> impl Future<Output = Result<Option<EntryRow>, StorageError>> + Send;

    /// The live key of `claim`, without claiming it.
    fn find_key(
        &mut self,
        claim: &KeyClaim,
    ) -> impl Future<Output = Result<Option<StoredKey>, StorageError>> + Send;

    /// Inserts the slug of the tenant unless the slug or the tenant already
    /// has one. [`StorageError::NotFound`] for an unknown tenant.
    fn insert_slug(&mut self, slug: &str) -> impl Future<Output = Result<(), StorageError>> + Send;

    /// The tenant of a slug, whatever the tenant of the session.
    fn slug_owner(
        &mut self,
        slug: &str,
    ) -> impl Future<Output = Result<Option<Uuid>, StorageError>> + Send;

    fn find_settings(
        &mut self,
    ) -> impl Future<Output = Result<Option<SettingsRow>, StorageError>> + Send;
    fn upsert_settings(
        &mut self,
        row: &SettingsRow,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    fn hours(&mut self) -> impl Future<Output = Result<Vec<IntervalRow>, StorageError>> + Send;
    fn replace_hours(
        &mut self,
        rows: &[IntervalRow],
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    /// Every staff member, in ascending id order.
    fn staff(&mut self) -> impl Future<Output = Result<Vec<StaffRow>, StorageError>> + Send;
    fn update_staff(
        &mut self,
        id: Uuid,
        name: &str,
        active: bool,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    fn shifts(
        &mut self,
    ) -> impl Future<Output = Result<Vec<(Uuid, IntervalRow)>, StorageError>> + Send;
    fn replace_shifts(
        &mut self,
        staff: Uuid,
        rows: &[IntervalRow],
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    fn services(&mut self) -> impl Future<Output = Result<Vec<ServiceRow>, StorageError>> + Send;
    /// [`StorageError::NotFound`] for an unknown tenant.
    fn upsert_service(
        &mut self,
        row: &ServiceRow,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    /// `(staff, service)` pairs, in ascending order.
    fn staff_services(
        &mut self,
    ) -> impl Future<Output = Result<Vec<(Uuid, Uuid)>, StorageError>> + Send;
    /// [`StorageError::NotFound`] for an unknown service.
    fn replace_staff_services(
        &mut self,
        staff: Uuid,
        services: &[Uuid],
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    /// [`StorageError::NotFound`] for an unknown service.
    fn insert_booking(
        &mut self,
        row: &BookingRow,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    fn find_booking(
        &mut self,
        key: BookingKey,
    ) -> impl Future<Output = Result<Option<BookingRow>, StorageError>> + Send;
}

/// The methods of [`BusinessSession`] whose SQL is the same on both
/// databases. Needs `tx` and `tenant` fields.
macro_rules! shared_queries {
    () => {
        async fn insert_slug(&mut self, slug: &str) -> Result<(), StorageError> {
            known(
                sqlx::query(
                    "INSERT INTO business_slugs (slug, tenant_id) VALUES ($1, $2) \
                     ON CONFLICT DO NOTHING",
                )
                .bind(slug)
                .bind(self.tenant)
                .execute(&mut *self.tx)
                .await,
            )
        }

        async fn slug_owner(&mut self, slug: &str) -> Result<Option<Uuid>, StorageError> {
            db(
                sqlx::query_scalar("SELECT tenant_id FROM business_slugs WHERE slug = $1")
                    .bind(slug)
                    .fetch_optional(&mut *self.tx)
                    .await,
            )
        }

        async fn find_settings(&mut self) -> Result<Option<SettingsRow>, StorageError> {
            let row = db(sqlx::query(
                "SELECT g.slug, s.name, s.time_zone, s.currency, s.locale, s.slot_step_seconds, \
                        s.buffer_policy, s.min_advance_seconds, s.max_advance_seconds, \
                        s.min_notice_seconds, s.max_active_per_phone, s.email_confirmation, \
                        s.email_rescheduled, s.email_cancelled, s.email_reminder_hours \
                 FROM business_settings s JOIN business_slugs g ON g.tenant_id = s.tenant_id \
                 WHERE s.tenant_id = $1",
            )
            .bind(self.tenant)
            .fetch_optional(&mut *self.tx)
            .await)?;
            row.map(|r| {
                Ok(SettingsRow {
                    slug: db(r.try_get(0))?,
                    name: db(r.try_get(1))?,
                    time_zone: db(r.try_get(2))?,
                    currency: db(r.try_get(3))?,
                    locale: db(r.try_get(4))?,
                    slot_step: db(r.try_get(5))?,
                    buffer_policy: db(r.try_get(6))?,
                    min_advance: db(r.try_get(7))?,
                    max_advance: db(r.try_get(8))?,
                    min_notice: db(r.try_get(9))?,
                    max_active_per_phone: db(r.try_get(10))?,
                    email_confirmation: db(r.try_get(11))?,
                    email_rescheduled: db(r.try_get(12))?,
                    email_cancelled: db(r.try_get(13))?,
                    email_reminder_hours: db(r.try_get(14))?,
                })
            })
            .transpose()
        }

        async fn upsert_settings(&mut self, row: &SettingsRow) -> Result<(), StorageError> {
            db(sqlx::query(
                "INSERT INTO business_settings \
                 (tenant_id, name, time_zone, currency, locale, slot_step_seconds, buffer_policy, \
                  min_advance_seconds, max_advance_seconds, min_notice_seconds, \
                  max_active_per_phone, email_confirmation, email_rescheduled, \
                  email_cancelled, email_reminder_hours) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15) \
                 ON CONFLICT (tenant_id) DO UPDATE SET \
                  name = excluded.name, time_zone = excluded.time_zone, \
                  currency = excluded.currency, locale = excluded.locale, \
                  slot_step_seconds = excluded.slot_step_seconds, \
                  buffer_policy = excluded.buffer_policy, \
                  min_advance_seconds = excluded.min_advance_seconds, \
                  max_advance_seconds = excluded.max_advance_seconds, \
                  min_notice_seconds = excluded.min_notice_seconds, \
                  max_active_per_phone = excluded.max_active_per_phone, \
                  email_confirmation = excluded.email_confirmation, \
                  email_rescheduled = excluded.email_rescheduled, \
                  email_cancelled = excluded.email_cancelled, \
                  email_reminder_hours = excluded.email_reminder_hours",
            )
            .bind(self.tenant)
            .bind(&row.name)
            .bind(&row.time_zone)
            .bind(&row.currency)
            .bind(&row.locale)
            .bind(row.slot_step)
            .bind(&row.buffer_policy)
            .bind(row.min_advance)
            .bind(row.max_advance)
            .bind(row.min_notice)
            .bind(row.max_active_per_phone)
            .bind(row.email_confirmation)
            .bind(row.email_rescheduled)
            .bind(row.email_cancelled)
            .bind(row.email_reminder_hours)
            .execute(&mut *self.tx)
            .await)?;
            Ok(())
        }

        async fn hours(&mut self) -> Result<Vec<IntervalRow>, StorageError> {
            let rows = db(sqlx::query(
                "SELECT weekday, start_minute, end_minute FROM business_hours \
                 WHERE tenant_id = $1",
            )
            .bind(self.tenant)
            .fetch_all(&mut *self.tx)
            .await)?;
            rows.iter()
                .map(|r| {
                    Ok(IntervalRow {
                        weekday: db(r.try_get(0))?,
                        start: db(r.try_get(1))?,
                        end: db(r.try_get(2))?,
                    })
                })
                .collect()
        }

        async fn replace_hours(&mut self, rows: &[IntervalRow]) -> Result<(), StorageError> {
            db(sqlx::query("DELETE FROM business_hours WHERE tenant_id = $1")
                .bind(self.tenant)
                .execute(&mut *self.tx)
                .await)?;
            for row in rows {
                db(sqlx::query(
                    "INSERT INTO business_hours (tenant_id, weekday, start_minute, end_minute) \
                     VALUES ($1, $2, $3, $4)",
                )
                .bind(self.tenant)
                .bind(row.weekday)
                .bind(row.start)
                .bind(row.end)
                .execute(&mut *self.tx)
                .await)?;
            }
            Ok(())
        }

        async fn staff(&mut self) -> Result<Vec<StaffRow>, StorageError> {
            let rows = db(sqlx::query(
                "SELECT id, name, active, config_version FROM staff \
                 WHERE tenant_id = $1 ORDER BY id",
            )
            .bind(self.tenant)
            .fetch_all(&mut *self.tx)
            .await)?;
            rows.iter()
                .map(|r| {
                    Ok(StaffRow {
                        id: db(r.try_get(0))?,
                        name: db(r.try_get(1))?,
                        active: db(r.try_get(2))?,
                        config_version: db(r.try_get(3))?,
                    })
                })
                .collect()
        }

        async fn update_staff(
            &mut self,
            id: Uuid,
            name: &str,
            active: bool,
        ) -> Result<(), StorageError> {
            db(sqlx::query(
                "UPDATE staff SET name = $3, active = $4 WHERE tenant_id = $1 AND id = $2",
            )
            .bind(self.tenant)
            .bind(id)
            .bind(name)
            .bind(active)
            .execute(&mut *self.tx)
            .await)?;
            Ok(())
        }

        async fn shifts(&mut self) -> Result<Vec<(Uuid, IntervalRow)>, StorageError> {
            let rows = db(sqlx::query(
                "SELECT staff_id, weekday, start_minute, end_minute FROM staff_shifts \
                 WHERE tenant_id = $1",
            )
            .bind(self.tenant)
            .fetch_all(&mut *self.tx)
            .await)?;
            rows.iter()
                .map(|r| {
                    let interval = IntervalRow {
                        weekday: db(r.try_get(1))?,
                        start: db(r.try_get(2))?,
                        end: db(r.try_get(3))?,
                    };
                    Ok((db(r.try_get(0))?, interval))
                })
                .collect()
        }

        async fn replace_shifts(
            &mut self,
            staff: Uuid,
            rows: &[IntervalRow],
        ) -> Result<(), StorageError> {
            db(
                sqlx::query("DELETE FROM staff_shifts WHERE tenant_id = $1 AND staff_id = $2")
                    .bind(self.tenant)
                    .bind(staff)
                    .execute(&mut *self.tx)
                    .await,
            )?;
            for row in rows {
                db(sqlx::query(
                    "INSERT INTO staff_shifts \
                     (tenant_id, staff_id, weekday, start_minute, end_minute) \
                     VALUES ($1, $2, $3, $4, $5)",
                )
                .bind(self.tenant)
                .bind(staff)
                .bind(row.weekday)
                .bind(row.start)
                .bind(row.end)
                .execute(&mut *self.tx)
                .await)?;
            }
            Ok(())
        }

        async fn services(&mut self) -> Result<Vec<ServiceRow>, StorageError> {
            let rows = db(sqlx::query(
                "SELECT id, name, duration_seconds, buffer_seconds, price_minor, active \
                 FROM services WHERE tenant_id = $1 ORDER BY name, id",
            )
            .bind(self.tenant)
            .fetch_all(&mut *self.tx)
            .await)?;
            rows.iter()
                .map(|r| {
                    Ok(ServiceRow {
                        id: db(r.try_get(0))?,
                        name: db(r.try_get(1))?,
                        duration: db(r.try_get(2))?,
                        buffer: db(r.try_get(3))?,
                        price_minor: db(r.try_get(4))?,
                        active: db(r.try_get(5))?,
                    })
                })
                .collect()
        }

        async fn upsert_service(&mut self, row: &ServiceRow) -> Result<(), StorageError> {
            known(
                sqlx::query(
                    "INSERT INTO services \
                     (tenant_id, id, name, duration_seconds, buffer_seconds, price_minor, active) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7) \
                     ON CONFLICT (tenant_id, id) DO UPDATE SET \
                      name = excluded.name, duration_seconds = excluded.duration_seconds, \
                      buffer_seconds = excluded.buffer_seconds, \
                      price_minor = excluded.price_minor, active = excluded.active",
                )
                .bind(self.tenant)
                .bind(row.id)
                .bind(&row.name)
                .bind(row.duration)
                .bind(row.buffer)
                .bind(row.price_minor)
                .bind(row.active)
                .execute(&mut *self.tx)
                .await,
            )
        }

        async fn staff_services(&mut self) -> Result<Vec<(Uuid, Uuid)>, StorageError> {
            db(sqlx::query_as(
                "SELECT staff_id, service_id FROM staff_services \
                 WHERE tenant_id = $1 ORDER BY staff_id, service_id",
            )
            .bind(self.tenant)
            .fetch_all(&mut *self.tx)
            .await)
        }

        async fn replace_staff_services(
            &mut self,
            staff: Uuid,
            services: &[Uuid],
        ) -> Result<(), StorageError> {
            db(
                sqlx::query("DELETE FROM staff_services WHERE tenant_id = $1 AND staff_id = $2")
                    .bind(self.tenant)
                    .bind(staff)
                    .execute(&mut *self.tx)
                    .await,
            )?;
            for service in services {
                known(
                    sqlx::query(
                        "INSERT INTO staff_services (tenant_id, staff_id, service_id) \
                         VALUES ($1, $2, $3)",
                    )
                    .bind(self.tenant)
                    .bind(staff)
                    .bind(service)
                    .execute(&mut *self.tx)
                    .await,
                )?;
            }
            Ok(())
        }

        async fn insert_booking(&mut self, row: &BookingRow) -> Result<(), StorageError> {
            known(
                sqlx::query(
                    "INSERT INTO bookings \
                     (tenant_id, id, service_id, service_name, price_minor, currency, \
                      customer_name, customer_phone, customer_email, source, manage_token_hash) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
                )
                .bind(self.tenant)
                .bind(row.id)
                .bind(row.service)
                .bind(&row.service_name)
                .bind(row.price_minor)
                .bind(&row.currency)
                .bind(&row.customer_name)
                .bind(&row.customer_phone)
                .bind(&row.customer_email)
                .bind(&row.source)
                .bind(&row.manage_token_hash)
                .execute(&mut *self.tx)
                .await,
            )
        }

        async fn find_booking(
            &mut self,
            key: BookingKey,
        ) -> Result<Option<BookingRow>, StorageError> {
            macro_rules! select {
                ($condition:literal) => {
                    concat!(
                        "SELECT id, service_id, service_name, price_minor, currency, \
                         customer_name, customer_phone, customer_email, source, \
                         manage_token_hash FROM bookings WHERE tenant_id = $1 AND ",
                        $condition
                    )
                };
            }
            let query = match key {
                BookingKey::Id(id) => sqlx::query(select!("id = $2")).bind(self.tenant).bind(id),
                BookingKey::Token(hash) => sqlx::query(select!(
                    "(manage_token_hash = $2 OR id = \
                      (SELECT booking_id FROM booking_email_tokens \
                       WHERE tenant_id = $1 AND token_hash = $2))"
                ))
                .bind(self.tenant)
                .bind(hash.to_vec()),
            };
            let row = db(query.fetch_optional(&mut *self.tx).await)?;
            row.map(|r| {
                Ok(BookingRow {
                    id: db(r.try_get(0))?,
                    service: db(r.try_get(1))?,
                    service_name: db(r.try_get(2))?,
                    price_minor: db(r.try_get(3))?,
                    currency: db(r.try_get(4))?,
                    customer_name: db(r.try_get(5))?,
                    customer_phone: db(r.try_get(6))?,
                    customer_email: db(r.try_get(7))?,
                    source: db(r.try_get(8))?,
                    manage_token_hash: db(r.try_get(9))?,
                })
            })
            .transpose()
        }
    };
}

pub(crate) use shared_queries;
