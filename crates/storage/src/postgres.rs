//! The PostgreSQL adapter.
//!
//! The overlap guard is the `EXCLUDE` constraint `agenda_entries_no_overlap`;
//! SQLSTATE `23P01` maps to [`tempro_core::Rejection::Taken`] in the flows.
//! Every transaction sets its tenant with `set_config('app.tenant_id', ...,
//! true)`, so row-level security scopes it, and the connection must use the
//! non-owner application role (a member of `tempro_app`). The exception are
//! the transactions of the job worker: they set `app.job_worker` instead,
//! which opens the jobs of every tenant and nothing else, and those of the
//! sign-in to the panel (see `panel`).

mod business;
mod configuration;
mod emails;
pub(crate) mod jobs;
mod panel;

use std::sync::Arc;

use sqlx::postgres::{PgPool, PgPoolOptions};
use sqlx::{Connection, PgConnection, Postgres, Row, Transaction};
use tempro_core::StorageError;
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::engine::{
    DEFAULT_BLOCK_ATTEMPTS, Engine, impl_ownership_port, impl_panel_ports, impl_ports,
};
use crate::error::{
    ACQUIRE_TIMEOUT, DEADLOCK_DETECTED, EXCLUSION_VIOLATION, FOREIGN_KEY_VIOLATION,
    SERIALIZATION_FAILURE, backend, committed, db, sqlstate,
};
use crate::migrations::{RevertError, check_target, revert};
use crate::session::{
    Backend, Claim, EntryRow, KeyClaim, Kind, Session, StoredKey, Write, parse_status,
};

pub(crate) static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("migrations/postgres");

/// Applies the PostgreSQL migrations. Run it as the owner of the schema (not
/// as the application role): it creates the extension, the tables, the
/// `tempro_app` role if missing, the grants and the row-level security.
///
/// # Errors
/// [`StorageError::Unavailable`] when the server cannot be reached, and
/// [`StorageError::Backend`] when it refuses the connection or migrating fails.
pub async fn migrate_postgres(owner_url: &str) -> Result<(), StorageError> {
    let pool = db(PgPoolOptions::new()
        .max_connections(1)
        .connect(owner_url)
        .await)?;
    let result = MIGRATOR
        .run(&pool)
        .await
        .map_err(|e| StorageError::Backend(format!("migration failed: {e}")));
    pool.close().await;
    result
}

/// Reverts every applied migration newer than `target`, newest first, and
/// returns their versions (none when the schema is already there). Run it as
/// the owner of the schema.
///
/// **Data written since those migrations is lost.** Going back to version 1
/// also removes tenant isolation; the application role loses all access.
///
/// # Errors
/// [`RevertError`]; every refusal leaves the database unchanged, and an
/// invalid `target` is reported without connecting.
pub async fn revert_postgres(owner_url: &str, target: i64) -> Result<Vec<i64>, RevertError> {
    check_target(&MIGRATOR, target)?;
    let mut conn = db(PgConnection::connect(owner_url).await)?;
    let result = revert(&MIGRATOR, &mut conn, target).await;
    // Closing the session also releases the migration lock after an error.
    let closed = db(conn.close().await);
    let reverted = result?;
    closed?;
    Ok(reverted)
}

/// Columns of [`EntryRow`], with instants as epoch seconds.
macro_rules! entry_columns {
    () => {
        "id, staff_id, kind, booking_id, \
         EXTRACT(EPOCH FROM start_at)::bigint, \
         EXTRACT(EPOCH FROM service_end)::bigint, \
         EXTRACT(EPOCH FROM blocked_until)::bigint, status"
    };
}

use entry_columns;

/// PostgreSQL storage. Implements the core storage ports.
#[derive(Debug, Clone)]
pub struct PostgresStore {
    engine: Engine<PgBackend>,
}

impl PostgresStore {
    /// Connects as the application role. The role must not own the tables, be
    /// a superuser or have `BYPASSRLS`, or row-level security would not hold.
    ///
    /// Waits up to 30 seconds for a server that is still starting.
    ///
    /// # Errors
    /// [`StorageError::Unavailable`] when the server cannot be reached in
    /// time, [`StorageError::Backend`] when it refuses the connection.
    pub async fn connect(url: &str, max_connections: u32) -> Result<Self, StorageError> {
        // The timeout of a pool also limits its first connection, so the
        // wait uses a pool with the default one, not the one for requests.
        let startup = PgPoolOptions::new().max_connections(1);
        db(startup.connect(url).await)?.close().await;
        let pool = db(PgPoolOptions::new()
            .max_connections(max_connections)
            .acquire_timeout(ACQUIRE_TIMEOUT)
            .connect(url)
            .await)?;
        Ok(Self::from_pool(pool))
    }

    /// Wraps an existing pool of application-role connections.
    #[must_use]
    pub fn from_pool(pool: PgPool) -> Self {
        let probe = Arc::default();
        Self {
            engine: Engine {
                backend: PgBackend { pool, probe },
                block_attempts: DEFAULT_BLOCK_ATTEMPTS,
            },
        }
    }

    /// Sets how many times a block merge is attempted when it keeps losing
    /// races (`23P01`).
    #[must_use]
    pub const fn with_block_attempts(mut self, attempts: u32) -> Self {
        self.engine.block_attempts = attempts;
        self
    }

    /// Closes every connection, waiting for those in use.
    pub async fn close(&self) {
        self.engine.backend.pool.close().await;
        self.engine.backend.probe.lock().await.take();
    }

    /// The underlying pool.
    #[must_use]
    pub const fn pool(&self) -> &PgPool {
        &self.engine.backend.pool
    }
}

impl_ports!(PostgresStore);
impl_panel_ports!(PostgresStore);
impl_ownership_port!(PostgresStore);

#[derive(Debug, Clone)]
pub(crate) struct PgBackend {
    pool: PgPool,
    /// The connection of `ping`, opened by the first one. Not a pool: sqlx
    /// pings a returned connection in the background without a time limit, so
    /// a silent network would keep it from the next ping.
    probe: Arc<Mutex<Option<PgConnection>>>,
}

impl Backend for PgBackend {
    type Session = PgSession;

    async fn begin(&self, tenant: Uuid, _write: bool) -> Result<PgSession, StorageError> {
        let tx = db(self.pool.begin().await)?;
        PgSession::scoped(tx, tenant).await
    }

    async fn begin_snapshot(&self, tenant: Uuid) -> Result<PgSession, StorageError> {
        // The default READ COMMITTED takes a new snapshot per statement.
        let begin = "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY";
        let tx = db(self.pool.begin_with(begin).await)?;
        PgSession::scoped(tx, tenant).await
    }

    async fn begin_panel(&self, _write: bool) -> Result<PgSession, StorageError> {
        self.begin_sign_in().await
    }

    async fn ping(&self) -> Result<(), StorageError> {
        let mut probe = self.probe.lock().await;
        if self.pool.is_closed() {
            return db(Err(sqlx::Error::PoolClosed));
        }
        // Taken out while in use: a ping that fails, or that the caller gives
        // up on, drops the connection.
        if let Some(mut conn) = probe.take()
            && conn.ping().await.is_ok()
        {
            *probe = Some(conn);
            return Ok(());
        }
        let options = self.pool.connect_options();
        *probe = Some(db(PgConnection::connect_with(&options).await)?);
        Ok(())
    }
}

pub(crate) struct PgSession {
    tx: Transaction<'static, Postgres>,
    tenant: Uuid,
}

impl PgSession {
    async fn scoped(
        tx: Transaction<'static, Postgres>,
        tenant: Uuid,
    ) -> Result<Self, StorageError> {
        let mut session = Self { tx, tenant };
        session.set_tenant(tenant).await?;
        Ok(session)
    }

    async fn set_tenant(&mut self, tenant: Uuid) -> Result<(), StorageError> {
        // Transaction-local: a pooled connection never carries a tenant over.
        db(sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
            .bind(tenant.to_string())
            .execute(&mut *self.tx)
            .await)?;
        self.tenant = tenant;
        Ok(())
    }
}

/// How long the job queue, its handlers, a request for a code, signing out
/// everywhere, a change from the panel and those of `tempro owner` wait for one
/// lock. It ends before the worker gives up on the call (25 s) and drops it: a dropped
/// call leaves its connection waiting in the server, and there are few for
/// everybody.
const LOCK_TIMEOUT: &str = "10s";

/// Limits how long the rest of the transaction waits for each lock.
async fn limit_lock_wait(tx: &mut Transaction<'static, Postgres>) -> Result<(), StorageError> {
    db(sqlx::query("SELECT set_config('lock_timeout', $1, true)")
        .bind(LOCK_TIMEOUT)
        .execute(&mut **tx)
        .await)?;
    Ok(())
}

fn entry_of(row: &sqlx::postgres::PgRow) -> Result<EntryRow, StorageError> {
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

/// Maps the result of a guarded write: `23P01` is the overlap guard firing.
fn guarded(
    result: Result<sqlx::postgres::PgQueryResult, sqlx::Error>,
) -> Result<Write, StorageError> {
    match result {
        Ok(_) => Ok(Write::Done),
        Err(error) => match sqlstate(&error).as_deref() {
            Some(EXCLUSION_VIOLATION) => Ok(Write::Overlap),
            Some(DEADLOCK_DETECTED | SERIALIZATION_FAILURE) => Ok(Write::Contended),
            _ => Err(backend(&error)),
        },
    }
}

impl Session for PgSession {
    async fn lock_staff(&mut self, staff: Uuid) -> Result<Option<i64>, StorageError> {
        let row = db(sqlx::query(
            "SELECT config_version FROM staff WHERE tenant_id = $1 AND id = $2 FOR UPDATE",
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
        // `start_at < end AND blocked_until > start` written as a range
        // overlap, so the gist index behind the EXCLUDE constraint serves it.
        let rows = db(sqlx::query(concat!(
            "SELECT ",
            entry_columns!(),
            " FROM agenda_entries \
             WHERE tenant_id = $1 AND staff_id = $2 AND status = 'active' \
               AND tstzrange(start_at, blocked_until, '[)') \
                   && tstzrange(to_timestamp($3::bigint), to_timestamp($4::bigint), '[)') \
             ORDER BY start_at"
        ))
        .bind(self.tenant)
        .bind(staff)
        .bind(start)
        .bind(end)
        .fetch_all(&mut *self.tx)
        .await)?;
        rows.iter().map(entry_of).collect()
    }

    async fn find_entry(&mut self, id: Uuid, lock: bool) -> Result<Option<EntryRow>, StorageError> {
        let sql = if lock {
            concat!(
                "SELECT ",
                entry_columns!(),
                " FROM agenda_entries WHERE tenant_id = $1 AND id = $2 FOR UPDATE"
            )
        } else {
            concat!(
                "SELECT ",
                entry_columns!(),
                " FROM agenda_entries WHERE tenant_id = $1 AND id = $2"
            )
        };
        let row = db(sqlx::query(sql)
            .bind(self.tenant)
            .bind(id)
            .fetch_optional(&mut *self.tx)
            .await)?;
        row.as_ref().map(entry_of).transpose()
    }

    async fn insert_entry(&mut self, row: &EntryRow) -> Result<Write, StorageError> {
        guarded(
            sqlx::query(
                "INSERT INTO agenda_entries \
                 (id, tenant_id, staff_id, kind, booking_id, start_at, service_end, blocked_until, status) \
                 VALUES ($1, $2, $3, $4, $5, to_timestamp($6::bigint), to_timestamp($7::bigint), \
                         to_timestamp($8::bigint), 'active')",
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
            .await,
        )
    }

    async fn move_entry(
        &mut self,
        id: Uuid,
        staff: Uuid,
        start: i64,
        service_end: i64,
        blocked_until: i64,
    ) -> Result<Write, StorageError> {
        // Updated in place: the EXCLUDE constraint checks the new range
        // against every other active entry atomically.
        let result = sqlx::query(
            "UPDATE agenda_entries \
             SET start_at = to_timestamp($4::bigint), service_end = to_timestamp($5::bigint), \
                 blocked_until = to_timestamp($6::bigint) \
             WHERE tenant_id = $1 AND id = $2 AND staff_id = $3 \
               AND kind = 'appointment' AND status = 'active'",
        )
        .bind(self.tenant)
        .bind(id)
        .bind(staff)
        .bind(start)
        .bind(service_end)
        .bind(blocked_until)
        .execute(&mut *self.tx)
        .await;
        match result {
            Ok(done) if done.rows_affected() == 0 => Err(StorageError::NotActive),
            other => guarded(other),
        }
    }

    async fn cancel_entry(&mut self, id: Uuid, kind: Kind) -> Result<bool, StorageError> {
        let done = db(sqlx::query(
            "UPDATE agenda_entries SET status = 'cancelled' \
             WHERE tenant_id = $1 AND id = $2 AND kind = $3 AND status = 'active'",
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
        // One statement claims a free key, or reclaims an expired one; a
        // concurrent live claim makes it wait for that transaction and then
        // claim nothing.
        let claimed = db(sqlx::query(
            "INSERT INTO idempotency_keys \
             (tenant_id, operation, caller, idempotency_key, payload_hash, created_at, expires_at) \
             VALUES ($1, $2, $3, $4, $5, to_timestamp($6::bigint), to_timestamp($7::bigint)) \
             ON CONFLICT (tenant_id, operation, caller, idempotency_key) DO UPDATE \
             SET payload_hash = EXCLUDED.payload_hash, appointment_id = NULL, response = NULL, \
                 created_at = EXCLUDED.created_at, expires_at = EXCLUDED.expires_at \
             WHERE idempotency_keys.expires_at <= EXCLUDED.created_at \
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
             WHERE tenant_id = $1 AND operation = $2 AND caller = $3 AND idempotency_key = $4",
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
            "UPDATE idempotency_keys SET appointment_id = $5, response = $6 \
             WHERE tenant_id = $1 AND operation = $2 AND caller = $3 AND idempotency_key = $4",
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
        db(sqlx::query("INSERT INTO tenants (id) VALUES ($1)")
            .bind(self.tenant)
            .execute(&mut *self.tx)
            .await)?;
        Ok(())
    }

    async fn create_staff(&mut self, staff: Uuid) -> Result<(), StorageError> {
        match sqlx::query("INSERT INTO staff (tenant_id, id) VALUES ($1, $2)")
            .bind(self.tenant)
            .bind(staff)
            .execute(&mut *self.tx)
            .await
        {
            Ok(_) => Ok(()),
            Err(e) if sqlstate(&e).as_deref() == Some(FOREIGN_KEY_VIOLATION) => {
                Err(StorageError::NotFound)
            }
            Err(e) => Err(backend(&e)),
        }
    }

    async fn bump_config(&mut self, staff: Uuid) -> Result<Option<i64>, StorageError> {
        let row = db(sqlx::query(
            "UPDATE staff SET config_version = config_version + 1 \
             WHERE tenant_id = $1 AND id = $2 RETURNING config_version",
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
