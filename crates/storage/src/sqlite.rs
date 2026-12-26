//! The SQLite adapter (self-hosted default).
//!
//! SQLite has no exclusion constraints, so the guard is the transaction: every
//! write runs in `BEGIN IMMEDIATE` (one writer at a time), loads the agenda,
//! runs the overlap `SELECT` (`start_at < :blocked_until AND :start <
//! blocked_until`, active entries of the same tenant and professional) and only
//! then writes. Bookings, moves and block inserts all run that `SELECT`.
//! Every connection has `foreign_keys = ON` and a busy timeout.

mod business;
mod configuration;
mod emails;
pub(crate) mod jobs;
mod panel;

use std::str::FromStr;
use std::time::Duration;

use sqlx::sqlite::{
    SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions, SqliteRow,
    SqliteSynchronous,
};
use sqlx::{Connection, Executor, Row, Sqlite, SqliteConnection, Transaction};
use tempro_core::StorageError;
use uuid::Uuid;

use crate::engine::{
    DEFAULT_BLOCK_ATTEMPTS, Engine, impl_ownership_port, impl_panel_ports, impl_ports,
};
use crate::error::{ACQUIRE_TIMEOUT, backend, committed, db};
use crate::migrations::{RevertError, check_target, revert};
use crate::session::{
    Backend, Claim, EntryRow, KeyClaim, Kind, Session, StoredKey, Write, parse_status,
};

pub(crate) static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("migrations/sqlite");

/// How long a connection waits for the write lock before `SQLITE_BUSY`.
pub const BUSY_TIMEOUT: Duration = Duration::from_secs(15);

/// Reverts every applied migration newer than `target`, newest first, and
/// returns their versions (none when the schema is already there).
///
/// **Data written since those migrations is lost.** Stop the server first:
/// SQLite has no lock that spans the whole operation.
///
/// # Errors
/// [`RevertError`]; every refusal leaves the database unchanged, and an
/// invalid `target` is reported without opening it. A missing file is an
/// error, never a new database.
pub async fn revert_sqlite(url: &str, target: i64) -> Result<Vec<i64>, RevertError> {
    check_target(&MIGRATOR, target)?;
    let options = contract_options(parse_url(url)?).create_if_missing(false);
    let mut conn = db(SqliteConnection::connect_with(&options).await)?;
    let result = revert(&MIGRATOR, &mut conn, target).await;
    let closed = db(conn.close().await);
    let reverted = result?;
    closed?;
    Ok(reverted)
}

fn parse_url(url: &str) -> Result<SqliteConnectOptions, StorageError> {
    SqliteConnectOptions::from_str(url)
        .map_err(|_| StorageError::Backend("invalid SQLite URL".to_owned()))
}

/// `options` completed with what the contract requires on every connection.
fn contract_options(options: SqliteConnectOptions) -> SqliteConnectOptions {
    options
        .foreign_keys(true)
        .busy_timeout(BUSY_TIMEOUT)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
}

/// Columns of [`EntryRow`].
macro_rules! entry_columns {
    () => {
        "id, staff_id, kind, booking_id, start_at, service_end, blocked_until, status"
    };
}

use entry_columns;

/// SQLite storage. Implements the core storage ports.
#[derive(Debug, Clone)]
pub struct SqliteStore {
    engine: Engine<SqliteBackend>,
}

impl SqliteStore {
    /// Opens (creating it if missing) the database at `url`
    /// (`sqlite://path/to/file.db`). Use a file: every pooled connection
    /// would otherwise see its own in-memory database.
    ///
    /// # Errors
    /// [`StorageError::Backend`] for an invalid URL, otherwise as
    /// [`SqliteStore::connect_with`].
    pub async fn connect(url: &str, max_connections: u32) -> Result<Self, StorageError> {
        Self::connect_with(parse_url(url)?, max_connections).await
    }

    /// Like [`SqliteStore::connect`] with explicit options. The options are
    /// completed with what the contract requires on **every** connection:
    /// `foreign_keys = ON`, a busy timeout, WAL and `create_if_missing`.
    ///
    /// # Errors
    /// [`StorageError::Unavailable`] when the file stays locked,
    /// [`StorageError::Backend`] when it cannot be opened.
    pub async fn connect_with(
        options: SqliteConnectOptions,
        max_connections: u32,
    ) -> Result<Self, StorageError> {
        let options = contract_options(options).create_if_missing(true);
        // Changing the file to WAL can wait for a lock as long as the busy
        // timeout, longer than the pool lets a request wait.
        let first = db(SqliteConnection::connect_with(&options).await)?;
        db(first.close().await)?;
        let pool = db(SqlitePoolOptions::new()
            .max_connections(max_connections)
            .acquire_timeout(ACQUIRE_TIMEOUT)
            .connect_with(options)
            .await)?;
        Ok(Self {
            engine: Engine {
                backend: SqliteBackend { pool },
                block_attempts: DEFAULT_BLOCK_ATTEMPTS,
            },
        })
    }

    /// Applies the embedded migrations.
    ///
    /// # Errors
    /// [`StorageError::Backend`] when a migration fails.
    pub async fn migrate(&self) -> Result<(), StorageError> {
        MIGRATOR
            .run(self.pool())
            .await
            .map_err(|e| StorageError::Backend(format!("migration failed: {e}")))
    }

    /// Sets how many times a block merge is attempted.
    #[must_use]
    pub const fn with_block_attempts(mut self, attempts: u32) -> Self {
        self.engine.block_attempts = attempts;
        self
    }

    /// Closes every connection, waiting for those in use.
    pub async fn close(&self) {
        self.engine.backend.pool.close().await;
    }

    /// The underlying pool.
    #[must_use]
    pub const fn pool(&self) -> &SqlitePool {
        &self.engine.backend.pool
    }
}

impl_ports!(SqliteStore);
impl_panel_ports!(SqliteStore);
impl_ownership_port!(SqliteStore);

#[derive(Debug, Clone)]
pub(crate) struct SqliteBackend {
    pool: SqlitePool,
}

impl Backend for SqliteBackend {
    type Session = SqliteSession;

    async fn begin(&self, tenant: Uuid, write: bool) -> Result<SqliteSession, StorageError> {
        // Every write takes the single write lock up front; the busy timeout
        // makes the others wait instead of failing.
        let tx = if write {
            db(self.pool.begin_with("BEGIN IMMEDIATE").await)?
        } else {
            db(self.pool.begin().await)?
        };
        Ok(SqliteSession { tx, tenant })
    }

    async fn begin_snapshot(&self, tenant: Uuid) -> Result<SqliteSession, StorageError> {
        // In WAL mode a read transaction keeps the snapshot of its first read.
        self.begin(tenant, false).await
    }

    async fn begin_panel(&self, write: bool) -> Result<SqliteSession, StorageError> {
        self.begin(Uuid::nil(), write).await
    }

    async fn ping(&self) -> Result<(), StorageError> {
        if self.pool.is_closed() {
            return db(Err(sqlx::Error::PoolClosed));
        }
        // Reads the header of the file. A new connection each time: an open
        // one can answer from its cache or from a file that was deleted. A
        // missing file is an error, not a new database.
        let options = self.pool.connect_options().as_ref().clone();
        let mut conn = db(SqliteConnection::connect_with(&options.create_if_missing(false)).await)?;
        db(conn.execute("PRAGMA schema_version").await)?;
        db(conn.close().await)
    }
}

pub(crate) struct SqliteSession {
    tx: Transaction<'static, Sqlite>,
    tenant: Uuid,
}

fn entry_of(row: &SqliteRow) -> Result<EntryRow, StorageError> {
    let kind: String = db(row.try_get(2))?;
    let status: String = db(row.try_get(7))?;
    Ok(EntryRow {
        id: db(row.try_get(0))?,
        staff: db(row.try_get(1))?,
        kind: Kind::parse(&kind)?,
        booking: db(row.try_get(3))?,
        start: db(row.try_get(4))?,
        service_end: db(row.try_get(5))?,
        blocked_until: db(row.try_get(6))?,
        status: parse_status(&status)?,
    })
}

impl SqliteSession {
    /// The overlap `SELECT`: any active entry of the same tenant and
    /// professional whose blocked range intersects `[start, blocked_until)`,
    /// other than `except`.
    async fn overlaps(
        &mut self,
        staff: Uuid,
        start: i64,
        blocked_until: i64,
        except: Option<Uuid>,
    ) -> Result<bool, StorageError> {
        let hit = db(sqlx::query(
            "SELECT 1 FROM agenda_entries \
             WHERE tenant_id = ?1 AND staff_id = ?2 AND status = 'active' \
               AND start_at < ?4 AND ?3 < blocked_until \
               AND (?5 IS NULL OR id <> ?5) \
             LIMIT 1",
        )
        .bind(self.tenant)
        .bind(staff)
        .bind(start)
        .bind(blocked_until)
        .bind(except)
        .fetch_optional(&mut *self.tx)
        .await)?;
        Ok(hit.is_some())
    }
}

impl Session for SqliteSession {
    async fn lock_staff(&mut self, staff: Uuid) -> Result<Option<i64>, StorageError> {
        // BEGIN IMMEDIATE already serializes every writer.
        let row = db(sqlx::query(
            "SELECT config_version FROM staff WHERE tenant_id = ?1 AND id = ?2",
        )
        .bind(self.tenant)
        .bind(staff)
        .fetch_optional(&mut *self.tx)
        .await)?;
        row.map(|r| db(r.try_get(0))).transpose()
    }

    async fn load_active(
        &mut self,
        staff: Uuid,
        start: i64,
        end: i64,
    ) -> Result<Vec<EntryRow>, StorageError> {
        let rows = db(sqlx::query(concat!(
            "SELECT ",
            entry_columns!(),
            " FROM agenda_entries \
             WHERE tenant_id = ?1 AND staff_id = ?2 AND status = 'active' \
               AND start_at < ?4 AND blocked_until > ?3 ORDER BY start_at"
        ))
        .bind(self.tenant)
        .bind(staff)
        .bind(start)
        .bind(end)
        .fetch_all(&mut *self.tx)
        .await)?;
        rows.iter().map(entry_of).collect()
    }

    async fn find_entry(
        &mut self,
        id: Uuid,
        _lock: bool,
    ) -> Result<Option<EntryRow>, StorageError> {
        let row = db(sqlx::query(concat!(
            "SELECT ",
            entry_columns!(),
            " FROM agenda_entries WHERE tenant_id = ?1 AND id = ?2"
        ))
        .bind(self.tenant)
        .bind(id)
        .fetch_optional(&mut *self.tx)
        .await)?;
        row.as_ref().map(entry_of).transpose()
    }

    async fn insert_entry(&mut self, row: &EntryRow) -> Result<Write, StorageError> {
        if self
            .overlaps(row.staff, row.start, row.blocked_until, None)
            .await?
        {
            return Ok(Write::Overlap);
        }
        db(sqlx::query(
            "INSERT INTO agenda_entries \
             (id, tenant_id, staff_id, kind, booking_id, start_at, service_end, blocked_until, status) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'active')",
        )
        .bind(row.id)
        .bind(self.tenant)
        .bind(row.staff)
        .bind(row.kind.as_str())
        .bind(row.booking)
        .bind(row.start)
        .bind(row.service_end)
        .bind(row.blocked_until)
        .execute(&mut *self.tx)
        .await)?;
        Ok(Write::Done)
    }

    async fn move_entry(
        &mut self,
        id: Uuid,
        staff: Uuid,
        start: i64,
        service_end: i64,
        blocked_until: i64,
    ) -> Result<Write, StorageError> {
        // The appointment is excluded from its own overlap check and updated
        // in place, never deleted and reinserted.
        if self.overlaps(staff, start, blocked_until, Some(id)).await? {
            return Ok(Write::Overlap);
        }
        let done = db(sqlx::query(
            "UPDATE agenda_entries SET start_at = ?4, service_end = ?5, blocked_until = ?6 \
             WHERE tenant_id = ?1 AND id = ?2 AND staff_id = ?3 \
               AND kind = 'appointment' AND status = 'active'",
        )
        .bind(self.tenant)
        .bind(id)
        .bind(staff)
        .bind(start)
        .bind(service_end)
        .bind(blocked_until)
        .execute(&mut *self.tx)
        .await)?;
        if done.rows_affected() == 0 {
            return Err(StorageError::NotActive);
        }
        Ok(Write::Done)
    }

    async fn cancel_entry(&mut self, id: Uuid, kind: Kind) -> Result<bool, StorageError> {
        let done = db(sqlx::query(
            "UPDATE agenda_entries SET status = 'cancelled' \
             WHERE tenant_id = ?1 AND id = ?2 AND kind = ?3 AND status = 'active'",
        )
        .bind(self.tenant)
        .bind(id)
        .bind(kind.as_str())
        .execute(&mut *self.tx)
        .await)?;
        Ok(done.rows_affected() > 0)
    }

    async fn savepoint(&mut self) -> Result<(), StorageError> {
        db(sqlx::query("SAVEPOINT tempro_candidate")
            .execute(&mut *self.tx)
            .await)?;
        Ok(())
    }

    async fn rollback_to_savepoint(&mut self) -> Result<(), StorageError> {
        db(sqlx::query("ROLLBACK TO SAVEPOINT tempro_candidate")
            .execute(&mut *self.tx)
            .await)?;
        Ok(())
    }

    async fn release_savepoint(&mut self) -> Result<(), StorageError> {
        db(sqlx::query("RELEASE SAVEPOINT tempro_candidate")
            .execute(&mut *self.tx)
            .await)?;
        Ok(())
    }

    async fn claim_key(&mut self, claim: &KeyClaim) -> Result<Claim, StorageError> {
        let claimed = db(sqlx::query(
            "INSERT INTO idempotency_keys \
             (tenant_id, operation, caller, idempotency_key, payload_hash, created_at, expires_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) \
             ON CONFLICT (tenant_id, operation, caller, idempotency_key) DO UPDATE \
             SET payload_hash = excluded.payload_hash, appointment_id = NULL, response = NULL, \
                 created_at = excluded.created_at, expires_at = excluded.expires_at \
             WHERE idempotency_keys.expires_at <= excluded.created_at \
             RETURNING 1",
        )
        .bind(self.tenant)
        .bind(claim.operation)
        .bind(&claim.caller)
        .bind(claim.key)
        .bind(&claim.payload_hash[..])
        .bind(claim.now)
        .bind(claim.expires_at)
        .fetch_optional(&mut *self.tx)
        .await)?;
        if claimed.is_some() {
            return Ok(Claim::Claimed);
        }
        let row = db(sqlx::query(
            "SELECT payload_hash, response FROM idempotency_keys \
             WHERE tenant_id = ?1 AND operation = ?2 AND caller = ?3 AND idempotency_key = ?4",
        )
        .bind(self.tenant)
        .bind(claim.operation)
        .bind(&claim.caller)
        .bind(claim.key)
        .fetch_one(&mut *self.tx)
        .await)?;
        Ok(Claim::Existing(StoredKey {
            payload_hash: db(row.try_get(0))?,
            response: db(row.try_get(1))?,
        }))
    }

    async fn complete_key(
        &mut self,
        claim: &KeyClaim,
        appointment: Uuid,
        response: &str,
    ) -> Result<(), StorageError> {
        db(sqlx::query(
            "UPDATE idempotency_keys SET appointment_id = ?5, response = ?6 \
             WHERE tenant_id = ?1 AND operation = ?2 AND caller = ?3 AND idempotency_key = ?4",
        )
        .bind(self.tenant)
        .bind(claim.operation)
        .bind(&claim.caller)
        .bind(claim.key)
        .bind(appointment)
        .bind(response)
        .execute(&mut *self.tx)
        .await)?;
        Ok(())
    }

    async fn create_tenant(&mut self) -> Result<(), StorageError> {
        db(sqlx::query("INSERT INTO tenants (id) VALUES (?1)")
            .bind(self.tenant)
            .execute(&mut *self.tx)
            .await)?;
        Ok(())
    }

    async fn create_staff(&mut self, staff: Uuid) -> Result<(), StorageError> {
        match sqlx::query("INSERT INTO staff (tenant_id, id) VALUES (?1, ?2)")
            .bind(self.tenant)
            .bind(staff)
            .execute(&mut *self.tx)
            .await
        {
            Ok(_) => Ok(()),
            // SQLite reports foreign key failures with the extended code
            // 787 (SQLITE_CONSTRAINT_FOREIGNKEY).
            Err(e)
                if e.as_database_error()
                    .is_some_and(sqlx::error::DatabaseError::is_foreign_key_violation) =>
            {
                Err(StorageError::NotFound)
            }
            Err(e) => Err(backend(&e)),
        }
    }

    async fn bump_config(&mut self, staff: Uuid) -> Result<Option<i64>, StorageError> {
        let row = db(sqlx::query(
            "UPDATE staff SET config_version = config_version + 1 \
             WHERE tenant_id = ?1 AND id = ?2 RETURNING config_version",
        )
        .bind(self.tenant)
        .bind(staff)
        .fetch_optional(&mut *self.tx)
        .await)?;
        row.map(|r| db(r.try_get(0))).transpose()
    }

    async fn commit(self) -> Result<(), StorageError> {
        committed(self.tx.commit().await)
    }

    async fn rollback(self) -> Result<(), StorageError> {
        db(self.tx.rollback().await)
    }
}

#[cfg(test)]
mod tests {
    use tempro_core::EntryStatus;

    use super::*;

    fn entry(staff: Uuid, kind: Kind, start: i64, end: i64) -> EntryRow {
        let appointment = kind == Kind::Appointment;
        EntryRow {
            id: Uuid::new_v4(),
            staff,
            kind,
            booking: appointment.then(Uuid::new_v4),
            start,
            service_end: appointment.then_some(end),
            blocked_until: end,
            status: EntryStatus::Active,
        }
    }

    /// The overlap `SELECT` guards every write path of the adapter, block
    /// inserts and moves included, and ignores cancelled rows.
    #[tokio::test]
    async fn the_overlap_select_guards_block_inserts_and_moves() {
        let dir = std::env::temp_dir().join(format!("tempro-sqlite-unit-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("dir");
        let store =
            SqliteStore::connect_with(SqliteConnectOptions::new().filename(dir.join("t.db")), 2)
                .await
                .expect("connect");
        store.migrate().await.expect("migrate");

        let (tenant, staff) = (Uuid::new_v4(), Uuid::new_v4());
        let mut session = store
            .engine
            .backend
            .begin(tenant, true)
            .await
            .expect("session");
        session.create_tenant().await.expect("tenant");
        session.create_staff(staff).await.expect("staff");

        let appointment = entry(staff, Kind::Appointment, 900, 1000);
        assert_eq!(session.insert_entry(&appointment).await, Ok(Write::Done));
        // A block over the appointment is refused by the same SELECT.
        let overlapping = entry(staff, Kind::Block, 950, 1050);
        assert_eq!(session.insert_entry(&overlapping).await, Ok(Write::Overlap));
        // Adjacent is fine.
        let block = entry(staff, Kind::Block, 1000, 1100);
        assert_eq!(session.insert_entry(&block).await, Ok(Write::Done));
        // A move excludes the appointment itself but not the block.
        assert_eq!(
            session
                .move_entry(appointment.id, staff, 950, 1000, 1000)
                .await,
            Ok(Write::Done)
        );
        assert_eq!(
            session
                .move_entry(appointment.id, staff, 1050, 1100, 1100)
                .await,
            Ok(Write::Overlap)
        );
        // Another professional is a separate partition.
        let other_staff = Uuid::new_v4();
        session.create_staff(other_staff).await.expect("staff");
        assert_eq!(
            session
                .insert_entry(&entry(other_staff, Kind::Block, 1000, 1100))
                .await,
            Ok(Write::Done)
        );
        // Cancelled rows free their interval.
        assert_eq!(session.cancel_entry(block.id, Kind::Block).await, Ok(true));
        assert_eq!(session.cancel_entry(block.id, Kind::Block).await, Ok(false));
        assert_eq!(
            session
                .insert_entry(&entry(staff, Kind::Block, 1000, 1100))
                .await,
            Ok(Write::Done)
        );
        session.rollback().await.expect("rollback");
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }
}
