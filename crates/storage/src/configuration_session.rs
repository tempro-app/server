//! The session operations behind the changes made from the panel: the version
//! of the configuration and the days off.
//!
//! Dates cross as `YYYY-MM-DD`. Only how they and the instants are written
//! differs between the databases, so the SQL is written once here.

use std::future::Future;

use tempro_core::StorageError;
use uuid::Uuid;

use crate::session::Session;

/// One row of `days_off` without its reason.
#[derive(Debug)]
pub(crate) struct DayOffRow {
    pub(crate) id: Uuid,
    /// `None` for the whole business.
    pub(crate) staff: Option<Uuid>,
    pub(crate) first: String,
    pub(crate) last: String,
}

/// Operations of an open transaction. The writes come after
/// [`crate::business_session::BusinessSession::lock_config`].
pub(crate) trait ConfigurationSession: Session {
    /// The version of the configuration. `None` without settings.
    fn config_version(&mut self) -> impl Future<Output = Result<Option<i64>, StorageError>> + Send;

    /// Bumps that version, if there are settings, and returns the new one.
    fn bump_configuration(
        &mut self,
    ) -> impl Future<Output = Result<Option<i64>, StorageError>> + Send;

    /// Every day off by its first day, without the reasons.
    fn days_off(&mut self) -> impl Future<Output = Result<Vec<DayOffRow>, StorageError>> + Send;

    /// The reasons of the days off that have one: private.
    fn day_off_reasons(
        &mut self,
    ) -> impl Future<Output = Result<Vec<(Uuid, String)>, StorageError>> + Send;

    /// Deletes the days off whose last day is before `today`.
    fn delete_days_off_before(
        &mut self,
        today: &str,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    fn insert_day_off(
        &mut self,
        row: &DayOffRow,
        reason: Option<&str>,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    /// Deletes a day off and returns whose it was. `None` when there is none.
    fn delete_day_off(
        &mut self,
        id: Uuid,
    ) -> impl Future<Output = Result<Option<Option<Uuid>>, StorageError>> + Send;

    /// Active appointments of `staff` that start in `[from, until)`.
    fn count_appointments(
        &mut self,
        staff: Uuid,
        from: i64,
        until: i64,
    ) -> impl Future<Output = Result<i64, StorageError>> + Send;
}

/// The methods of [`ConfigurationSession`]: how to read a date, what turns a
/// text into one, and the condition of `count_appointments` on `$3` and `$4`.
macro_rules! configuration_queries {
    (first: $first:literal, last: $last:literal, date: $date:literal, starts: $starts:literal) => {
        async fn config_version(&mut self) -> Result<Option<i64>, StorageError> {
            db(sqlx::query_scalar(
                "SELECT config_version FROM business_settings WHERE tenant_id = $1",
            )
            .bind(self.tenant)
            .fetch_optional(&mut *self.tx)
            .await)
        }

        async fn bump_configuration(&mut self) -> Result<Option<i64>, StorageError> {
            db(sqlx::query_scalar(
                "UPDATE business_settings SET config_version = config_version + 1 \
                 WHERE tenant_id = $1 RETURNING config_version",
            )
            .bind(self.tenant)
            .fetch_optional(&mut *self.tx)
            .await)
        }

        async fn days_off(&mut self) -> Result<Vec<DayOffRow>, StorageError> {
            let rows = db(sqlx::query(concat!(
                "SELECT id, staff_id, ",
                $first,
                ", ",
                $last,
                " FROM days_off WHERE tenant_id = $1 ORDER BY first_day, last_day, id"
            ))
            .bind(self.tenant)
            .fetch_all(&mut *self.tx)
            .await)?;
            rows.iter()
                .map(|r| {
                    Ok(DayOffRow {
                        id: db(r.try_get(0))?,
                        staff: db(r.try_get(1))?,
                        first: db(r.try_get(2))?,
                        last: db(r.try_get(3))?,
                    })
                })
                .collect()
        }

        async fn day_off_reasons(&mut self) -> Result<Vec<(Uuid, String)>, StorageError> {
            db(sqlx::query_as(
                "SELECT id, reason FROM days_off WHERE tenant_id = $1 AND reason IS NOT NULL",
            )
            .bind(self.tenant)
            .fetch_all(&mut *self.tx)
            .await)
        }

        async fn delete_days_off_before(&mut self, today: &str) -> Result<(), StorageError> {
            db(sqlx::query(concat!(
                "DELETE FROM days_off WHERE tenant_id = $1 AND last_day < $2",
                $date
            ))
            .bind(self.tenant)
            .bind(today)
            .execute(&mut *self.tx)
            .await)?;
            Ok(())
        }

        async fn insert_day_off(
            &mut self,
            row: &DayOffRow,
            reason: Option<&str>,
        ) -> Result<(), StorageError> {
            db(sqlx::query(concat!(
                "INSERT INTO days_off (tenant_id, id, staff_id, first_day, last_day, reason) \
                 VALUES ($1, $2, $3, $4",
                $date,
                ", $5",
                $date,
                ", $6)"
            ))
            .bind(self.tenant)
            .bind(row.id)
            .bind(row.staff)
            .bind(&row.first)
            .bind(&row.last)
            .bind(reason)
            .execute(&mut *self.tx)
            .await)?;
            Ok(())
        }

        async fn delete_day_off(&mut self, id: Uuid) -> Result<Option<Option<Uuid>>, StorageError> {
            db(sqlx::query_scalar(
                "DELETE FROM days_off WHERE tenant_id = $1 AND id = $2 RETURNING staff_id",
            )
            .bind(self.tenant)
            .bind(id)
            .fetch_optional(&mut *self.tx)
            .await)
        }

        async fn count_appointments(
            &mut self,
            staff: Uuid,
            from: i64,
            until: i64,
        ) -> Result<i64, StorageError> {
            db(sqlx::query_scalar(concat!(
                "SELECT count(*) FROM agenda_entries \
                 WHERE tenant_id = $1 AND staff_id = $2 \
                   AND status = 'active' AND kind = 'appointment' AND ",
                $starts
            ))
            .bind(self.tenant)
            .bind(staff)
            .bind(from)
            .bind(until)
            .fetch_one(&mut *self.tx)
            .await)
        }
    };
}

pub(crate) use configuration_queries;
