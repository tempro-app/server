//! Fixtures shared by the real-database tests.
//!
//! SQLite tests always run (a temporary file per test). PostgreSQL tests need
//! `TEMPRO_TEST_POSTGRES_URL`, a superuser URL of a throwaway server, for
//! example `postgres://postgres:test@localhost:55432/postgres`; every test
//! creates (and drops) its own database. When the variable is unset the
//! PostgreSQL tests are skipped, unless `TEMPRO_REQUIRE_POSTGRES_TESTS` is set
//! (the dedicated CI job sets it): then they fail instead of passing silently.

#![allow(
    dead_code,
    unreachable_pub,
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic
)]

pub mod business;
pub mod jobs;
pub mod ownership;
pub mod panel;
pub mod proxy;
pub mod settings;
pub mod team;

use std::path::PathBuf;
use std::str::FromStr;

use jiff::civil::{Date, Weekday, date, time};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{Connection, PgConnection, PgPool, Row};
use tempro_core::{
    AgendaReader, AppointmentId, BlockStore, BookRequest, BookingDirectory, BookingEmailStore,
    BookingId, BookingPolicy, BookingStore, BufferPolicy, BusinessCalendar, BusinessConfigStore,
    BusinessDirectory, Caller, CancelRequest, ConfigurationStore, DailyInterval, IdempotencyKey,
    IdempotencyRequest, JobQueue, MemberStore, OwnershipStore, PayloadHash, RescheduleRequest,
    ServiceTiming, SignInStore, StaffConfig, StaffId, StaffRegistry, TenantId, TimeRange, UserId,
    WeeklySchedule,
};
use tempro_storage::{PostgresStore, SqliteStore, migrate_postgres};
use uuid::Uuid;

/// Everything the contract tests need from an adapter.
pub trait Store:
    BookingStore
    + BlockStore
    + AgendaReader
    + StaffRegistry
    + BusinessDirectory
    + BusinessConfigStore
    + ConfigurationStore
    + BookingDirectory
    + BookingEmailStore
    + JobQueue
    + MemberStore
    + OwnershipStore
    + SignInStore
    + ownership::TransferProbe
    + panel::PanelProbe
    + Probe
    + jobs::JobProbe
    + Clone
    + Send
    + Sync
    + 'static
{
}

impl<T> Store for T where
    T: BookingStore
        + BlockStore
        + AgendaReader
        + StaffRegistry
        + BusinessDirectory
        + BusinessConfigStore
        + ConfigurationStore
        + BookingDirectory
        + BookingEmailStore
        + JobQueue
        + MemberStore
        + OwnershipStore
        + SignInStore
        + ownership::TransferProbe
        + panel::PanelProbe
        + Probe
        + jobs::JobProbe
        + Clone
        + Send
        + Sync
        + 'static
{
}

/// Raw, tenant-scoped reads and writes that bypass the command flows.
pub trait Probe {
    /// Every agenda row of the tenant, cancelled ones included.
    fn count_entries(&self, tenant: TenantId) -> impl Future<Output = i64> + Send;
    /// Every booking row of the tenant.
    fn count_bookings(&self, tenant: TenantId) -> impl Future<Output = i64> + Send;
    /// Every idempotency key row of the tenant.
    fn count_keys(&self, tenant: TenantId) -> impl Future<Output = i64> + Send;
    /// The stored response of the tenant's only idempotency key.
    fn stored_response(&self, tenant: TenantId) -> impl Future<Output = Option<String>> + Send;
    /// Tries to set a cancelled appointment back to `active`; whether it worked.
    fn try_restore(&self, tenant: TenantId, id: AppointmentId)
    -> impl Future<Output = bool> + Send;
}

// ---------------------------------------------------------------- domain

pub const DAY: Date = date(2030, 3, 4); // a Monday

pub fn now() -> Timestamp {
    ts("2030-03-01T00:00:00Z")
}

pub fn ts(s: &str) -> Timestamp {
    s.parse().expect("valid timestamp literal")
}

/// `h:m` on [`DAY`] in UTC.
pub fn at(h: i8, m: i8) -> Timestamp {
    TimeZone::UTC
        .to_ambiguous_timestamp(DAY.to_datetime(time(h, m, 0, 0)))
        .compatible()
        .expect("resolvable")
}

pub fn range(start: Timestamp, end: Timestamp) -> TimeRange {
    TimeRange::new(start, end).expect("valid range")
}

pub fn mins(m: i64) -> SignedDuration {
    SignedDuration::from_mins(m)
}

pub fn weekly(from: i8, to: i8) -> WeeklySchedule {
    let mut schedule = WeeklySchedule::new();
    for day in [
        Weekday::Monday,
        Weekday::Tuesday,
        Weekday::Wednesday,
        Weekday::Thursday,
        Weekday::Friday,
        Weekday::Saturday,
        Weekday::Sunday,
    ] {
        schedule
            .add_interval(
                day,
                DailyInterval::new(time(from, 0, 0, 0), time(to, 0, 0, 0)).expect("interval"),
            )
            .expect("added");
    }
    schedule
}

/// Open 08:00-20:00 UTC, five-minute grid, bookings from now to a year ahead.
pub fn calendar() -> BusinessCalendar {
    BusinessCalendar {
        time_zone: TimeZone::UTC,
        opening_hours: weekly(8, 20),
        policy: BookingPolicy::new(
            mins(5),
            SignedDuration::ZERO,
            SignedDuration::from_hours(24 * 365),
            BufferPolicy::MayExceedClosing,
        )
        .expect("policy"),
        closed_days: Vec::new(),
    }
}

pub fn service(duration: i64, buffer: i64) -> ServiceTiming {
    ServiceTiming::new(mins(duration), mins(buffer)).expect("service")
}

pub fn idempotency(key: u128, caller: Caller, payload: u8) -> IdempotencyRequest {
    IdempotencyRequest {
        key: IdempotencyKey::new(Uuid::from_u128(key)),
        caller,
        payload_hash: PayloadHash::new([payload; 32]),
    }
}

pub fn business_user(n: u128) -> Caller {
    Caller::Business(UserId::new(Uuid::from_u128(n)))
}

/// A tenant with `staff` professionals, all on the 08:00-20:00 schedule.
#[derive(Debug, Clone)]
pub struct Fixture {
    pub tenant: TenantId,
    pub staff: Vec<StaffConfig>,
}

pub async fn fixture<S: StaffRegistry>(store: &S, staff: usize) -> Fixture {
    let tenant = TenantId::new(Uuid::new_v4());
    store.create_tenant(tenant).await.expect("tenant");
    let mut members = Vec::new();
    for _ in 0..staff {
        members.push(add_staff(store, tenant).await);
    }
    Fixture {
        tenant,
        staff: members,
    }
}

pub async fn add_staff<S: StaffRegistry>(store: &S, tenant: TenantId) -> StaffConfig {
    let staff = StaffId::new(Uuid::new_v4());
    store.create_staff(tenant, staff).await.expect("staff");
    StaffConfig {
        staff,
        schedule: weekly(8, 20),
        config_version: 0,
        days_off: Vec::new(),
    }
}

impl Fixture {
    pub fn id(&self, index: usize) -> StaffId {
        self.staff[index].staff
    }

    /// A booking of 30 minutes (no buffer) with fresh ids, trying the staff
    /// members at `who` in order.
    pub fn book(&self, start: Timestamp, who: &[usize]) -> BookRequest {
        self.book_service(start, who, service(30, 0))
    }

    pub fn book_service(
        &self,
        start: Timestamp,
        who: &[usize],
        service: ServiceTiming,
    ) -> BookRequest {
        BookRequest {
            tenant: self.tenant,
            calendar: calendar(),
            service,
            now: now(),
            start,
            booking: BookingId::new(Uuid::new_v4()),
            appointment: AppointmentId::new(Uuid::new_v4()),
            candidates: who.iter().map(|&i| self.staff[i].clone()).collect(),
            record: None,
            idempotency: None,
            jobs: Vec::new(),
        }
    }

    pub fn cancel(&self, appointment: AppointmentId) -> CancelRequest {
        CancelRequest {
            tenant: self.tenant,
            appointment,
            now: now(),
            customer_policy: None,
            idempotency: None,
            jobs: Vec::new(),
        }
    }

    pub fn reschedule(
        &self,
        appointment: AppointmentId,
        who: usize,
        start: Timestamp,
    ) -> RescheduleRequest {
        RescheduleRequest {
            tenant: self.tenant,
            appointment,
            calendar: calendar(),
            staff: self.staff[who].clone(),
            service: None,
            now: now(),
            start,
            customer_policy: None,
            idempotency: None,
            jobs: Vec::new(),
        }
    }

    /// The whole of [`DAY`] plus a margin on both sides.
    pub fn window() -> TimeRange {
        range(at(0, 0) - mins(24 * 60 * 7), at(0, 0) + mins(24 * 60 * 7))
    }
}

/// Active appointments of a professional as `(start, service_end, blocked_until)`.
pub async fn appointments<S: AgendaReader>(
    store: &S,
    fixture: &Fixture,
    staff: usize,
) -> Vec<(Timestamp, Timestamp, Timestamp)> {
    let loaded = store
        .load_agenda(fixture.tenant, fixture.id(staff), Fixture::window())
        .await
        .expect("agenda");
    let mut found: Vec<_> = loaded
        .appointments
        .iter()
        .map(|a| (a.start(), a.service_range().end(), a.blocked_range().end()))
        .collect();
    found.sort();
    found
}

// ---------------------------------------------------------------- SQLite

pub struct SqliteEnv {
    pub store: SqliteStore,
    pub path: PathBuf,
}

impl Drop for SqliteEnv {
    fn drop(&mut self) {
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// A fresh database file with the embedded migrations applied.
pub async fn sqlite() -> SqliteEnv {
    let env = sqlite_unmigrated().await;
    env.store.migrate().await.expect("migrate");
    env
}

/// A fresh database file without any migration applied.
pub async fn sqlite_unmigrated() -> SqliteEnv {
    let dir = std::env::temp_dir().join(format!("tempro-sqlite-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("tempro.db");
    let store = SqliteStore::connect_with(SqliteConnectOptions::new().filename(&path), 10)
        .await
        .expect("connect");
    SqliteEnv { store, path }
}

impl Probe for SqliteStore {
    async fn count_entries(&self, tenant: TenantId) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM agenda_entries WHERE tenant_id = ?1")
            .bind(tenant.as_uuid())
            .fetch_one(self.pool())
            .await
            .expect("count")
    }

    async fn count_bookings(&self, tenant: TenantId) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM bookings WHERE tenant_id = ?1")
            .bind(tenant.as_uuid())
            .fetch_one(self.pool())
            .await
            .expect("count")
    }

    async fn count_keys(&self, tenant: TenantId) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM idempotency_keys WHERE tenant_id = ?1")
            .bind(tenant.as_uuid())
            .fetch_one(self.pool())
            .await
            .expect("count")
    }

    async fn stored_response(&self, tenant: TenantId) -> Option<String> {
        sqlx::query_scalar("SELECT response FROM idempotency_keys WHERE tenant_id = ?1")
            .bind(tenant.as_uuid())
            .fetch_optional(self.pool())
            .await
            .expect("response")
            .flatten()
    }

    async fn try_restore(&self, tenant: TenantId, id: AppointmentId) -> bool {
        sqlx::query("UPDATE agenda_entries SET status = 'active' WHERE tenant_id = ?1 AND id = ?2")
            .bind(tenant.as_uuid())
            .bind(id.as_uuid())
            .execute(self.pool())
            .await
            .is_ok()
    }
}

// ------------------------------------------------------------ PostgreSQL

pub const POSTGRES_URL: &str = "TEMPRO_TEST_POSTGRES_URL";
pub const REQUIRE_POSTGRES: &str = "TEMPRO_REQUIRE_POSTGRES_TESTS";
const APP_ROLE_PASSWORD: &str = "tempro_app_test";

pub struct PostgresEnv {
    pub store: PostgresStore,
    /// Superuser connection pool of the test database (bypasses RLS).
    pub admin: PgPool,
    /// URL of the test database for the application role.
    pub app_url: String,
    /// URL of the test database for the superuser.
    pub admin_url: String,
    _database: PostgresDatabase,
}

/// An empty database of its own, dropped with this value.
pub struct PostgresDatabase {
    /// URL of the database for the application role.
    pub app_url: String,
    /// URL of the database for the superuser.
    pub admin_url: String,
    name: String,
    server_url: String,
}

impl Drop for PostgresDatabase {
    fn drop(&mut self) {
        let (server_url, database) = (self.server_url.clone(), self.name.clone());
        // Dropping a database is async: do it on a helper thread so it also
        // runs when the test panicked.
        let _ = std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("runtime");
            runtime.block_on(async {
                if let Ok(mut conn) = PgConnection::connect(&server_url).await {
                    let _ = sqlx::query(sqlx::AssertSqlSafe(format!(
                        "DROP DATABASE IF EXISTS {database} WITH (FORCE)"
                    )))
                    .execute(&mut conn)
                    .await;
                }
            });
        })
        .join();
    }
}

/// `url` with another user, password and database.
fn rewrite_url(url: &str, user: Option<(&str, &str)>, database: &str) -> String {
    let (scheme, rest) = url.split_once("://").expect("scheme");
    let authority_end = rest.find('/').unwrap_or(rest.len());
    let host = rest[..authority_end].rsplit('@').next().expect("host");
    let credentials = match user {
        Some((user, password)) => format!("{user}:{password}@"),
        None => rest[..authority_end]
            .rsplit_once('@')
            .map(|(c, _)| format!("{c}@"))
            .unwrap_or_default(),
    };
    format!("{scheme}://{credentials}{host}/{database}")
}

/// A fresh database without any migration applied; the application role
/// exists. `None` when PostgreSQL tests are skipped.
pub async fn postgres_database() -> Option<PostgresDatabase> {
    let Ok(server_url) = std::env::var(POSTGRES_URL) else {
        assert!(
            std::env::var_os(REQUIRE_POSTGRES).is_none(),
            "{POSTGRES_URL} is not set but {REQUIRE_POSTGRES} requires the PostgreSQL tests"
        );
        eprintln!("skipping: {POSTGRES_URL} is not set");
        return None;
    };
    let database = format!("tempro_test_{}", Uuid::new_v4().simple());
    let mut server = PgConnection::connect(&server_url).await.expect("server");
    // The role is cluster-wide: create it once, serialized across tests.
    sqlx::query("SELECT pg_advisory_lock(727274)")
        .execute(&mut server)
        .await
        .expect("lock");
    sqlx::query(
        "DO $$ BEGIN IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'tempro_app') THEN \
         CREATE ROLE tempro_app; END IF; END $$",
    )
    .execute(&mut server)
    .await
    .expect("role");
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "ALTER ROLE tempro_app LOGIN PASSWORD '{APP_ROLE_PASSWORD}' NOSUPERUSER NOBYPASSRLS"
    )))
    .execute(&mut server)
    .await
    .expect("alter role");
    sqlx::query("SELECT pg_advisory_unlock(727274)")
        .execute(&mut server)
        .await
        .expect("unlock");
    sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {database}")))
        .execute(&mut server)
        .await
        .expect("create database");
    drop(server);

    Some(PostgresDatabase {
        app_url: rewrite_url(
            &server_url,
            Some(("tempro_app", APP_ROLE_PASSWORD)),
            &database,
        ),
        admin_url: rewrite_url(&server_url, None, &database),
        name: database,
        server_url,
    })
}

/// A fresh database migrated as the owner, plus a store connected as the
/// non-owner application role. `None` when PostgreSQL tests are skipped.
pub async fn postgres() -> Option<PostgresEnv> {
    let database = postgres_database().await?;
    let (app_url, admin_url) = (database.app_url.clone(), database.admin_url.clone());
    migrate_postgres(&admin_url).await.expect("migrate");
    let store = PostgresStore::connect(&app_url, 20).await.expect("connect");
    let admin = PgPoolOptions::new()
        .max_connections(2)
        .connect_with(PgConnectOptions::from_str(&admin_url).expect("options"))
        .await
        .expect("admin pool");
    Some(PostgresEnv {
        store,
        admin,
        app_url,
        admin_url,
        _database: database,
    })
}

/// Runs `sql` (one `bigint` column) in a transaction scoped to `tenant`.
async fn scoped_scalar(
    store: &PostgresStore,
    tenant: TenantId,
    sql: &'static str,
) -> Option<String> {
    let mut tx = store.pool().begin().await.expect("tx");
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant.as_uuid().to_string())
        .execute(&mut *tx)
        .await
        .expect("tenant");
    let row = sqlx::query(sql)
        .fetch_optional(&mut *tx)
        .await
        .expect("query");
    tx.rollback().await.expect("rollback");
    row.and_then(|r| r.try_get::<Option<String>, _>(0).expect("column"))
}

impl Probe for PostgresStore {
    async fn count_entries(&self, tenant: TenantId) -> i64 {
        scoped_scalar(self, tenant, "SELECT count(*)::text FROM agenda_entries")
            .await
            .expect("count")
            .parse()
            .expect("number")
    }

    async fn count_bookings(&self, tenant: TenantId) -> i64 {
        scoped_scalar(self, tenant, "SELECT count(*)::text FROM bookings")
            .await
            .expect("count")
            .parse()
            .expect("number")
    }

    async fn count_keys(&self, tenant: TenantId) -> i64 {
        scoped_scalar(self, tenant, "SELECT count(*)::text FROM idempotency_keys")
            .await
            .expect("count")
            .parse()
            .expect("number")
    }

    async fn stored_response(&self, tenant: TenantId) -> Option<String> {
        scoped_scalar(self, tenant, "SELECT response FROM idempotency_keys").await
    }

    async fn try_restore(&self, tenant: TenantId, id: AppointmentId) -> bool {
        let mut tx = self.pool().begin().await.expect("tx");
        sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
            .bind(tenant.as_uuid().to_string())
            .execute(&mut *tx)
            .await
            .expect("tenant");
        sqlx::query("UPDATE agenda_entries SET status = 'active' WHERE id = $1")
            .bind(id.as_uuid())
            .execute(&mut *tx)
            .await
            .is_ok()
    }
}
