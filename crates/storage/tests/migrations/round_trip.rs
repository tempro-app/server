//! Up -> down -> up, one version at a time, on both backends.

use sqlx::migrate::{Migration, MigrationType, Migrator};
use sqlx::{PgPool, SqlitePool};
use tempro_storage::{RevertError, migrate_postgres, revert_postgres, revert_sqlite};

use crate::snapshot::{self, Snapshot, assert_same};
use crate::support::{PostgresDatabase, SqliteEnv, postgres_database, sqlite_unmigrated};
use crate::{latest, migrator, versions};

/// A database without any migration applied, and how to move its schema.
pub(crate) trait Schema {
    fn migrator(&self) -> &Migrator;
    /// Applies every migration up to `version`.
    async fn up_to(&self, version: i64);
    /// Applies every migration through the public API of the crate.
    async fn migrate(&self);
    /// Reverts through the public API of the crate.
    async fn revert(&self, target: i64) -> Result<Vec<i64>, RevertError>;
    /// Reverts everything: the public API refuses to.
    async fn down_to_zero(&self);
    async fn snapshot(&self) -> Snapshot;
    async fn execute(&self, sql: &'static str);
    /// Applied versions, oldest first.
    async fn applied(&self) -> Vec<i64>;
}

pub(crate) struct Postgres {
    pub(crate) database: PostgresDatabase,
    pub(crate) pool: PgPool,
    migrator: Migrator,
}

impl Postgres {
    /// `None` when PostgreSQL tests are skipped.
    pub(crate) async fn new() -> Option<Self> {
        let database = postgres_database().await?;
        Some(Self {
            pool: PgPool::connect(&database.admin_url).await.expect("connect"),
            migrator: migrator("postgres").await,
            database,
        })
    }
}

pub(crate) struct Sqlite {
    env: SqliteEnv,
    migrator: Migrator,
}

impl Sqlite {
    pub(crate) async fn new() -> Self {
        Self {
            env: sqlite_unmigrated().await,
            migrator: migrator("sqlite").await,
        }
    }

    pub(crate) fn pool(&self) -> &SqlitePool {
        self.env.store.pool()
    }

    pub(crate) fn url(&self) -> String {
        // Forward slashes keep Windows drive paths valid inside the URL.
        let path = self.env.path.to_string_lossy().replace('\\', "/");
        format!("sqlite://{path}")
    }
}

/// The methods that only differ in the pool.
macro_rules! schema_methods {
    ($pool:ident) => {
        fn migrator(&self) -> &Migrator {
            &self.migrator
        }

        async fn up_to(&self, version: i64) {
            let result = self.migrator.run_to(version, self.$pool()).await;
            result.unwrap_or_else(|e| panic!("up to {version}: {e}"));
        }

        async fn down_to_zero(&self) {
            self.migrator.undo(self.$pool(), 0).await.expect("down");
        }

        async fn execute(&self, sql: &'static str) {
            sqlx::query(sql)
                .execute(self.$pool())
                .await
                .expect("execute");
        }

        async fn applied(&self) -> Vec<i64> {
            sqlx::query_scalar("SELECT version FROM _sqlx_migrations ORDER BY version")
                .fetch_all(self.$pool())
                .await
                .expect("applied versions")
        }
    };
}

impl Postgres {
    pub(crate) fn pool(&self) -> &PgPool {
        &self.pool
    }
}

impl Schema for Postgres {
    schema_methods!(pool);

    async fn migrate(&self) {
        let result = migrate_postgres(&self.database.admin_url).await;
        result.expect("migrate");
    }

    async fn revert(&self, target: i64) -> Result<Vec<i64>, RevertError> {
        revert_postgres(&self.database.admin_url, target).await
    }

    async fn snapshot(&self) -> Snapshot {
        snapshot::postgres(&mut self.pool.acquire().await.expect("connection")).await
    }
}

impl Schema for Sqlite {
    schema_methods!(pool);

    async fn migrate(&self) {
        self.env.store.migrate().await.expect("migrate");
    }

    async fn revert(&self, target: i64) -> Result<Vec<i64>, RevertError> {
        revert_sqlite(&self.url(), target).await
    }

    async fn snapshot(&self) -> Snapshot {
        snapshot::sqlite(&mut self.pool().acquire().await.expect("connection")).await
    }
}

async fn every_down_restores_the_previous_version(db: &impl Schema) {
    let versions = versions(db.migrator());
    // The schema at version 0 (nothing applied) and after each up.
    let mut schemas = vec![(0, db.snapshot().await)];
    for &version in &versions {
        db.up_to(version).await;
        schemas.push((version, db.snapshot().await));
    }

    for step in schemas.windows(2).rev() {
        let [(previous, expected), (version, _)] = step else {
            unreachable!("windows of two");
        };
        if *previous == 0 {
            db.down_to_zero().await;
        } else {
            assert_eq!(db.revert(*previous).await, Ok(vec![*version]));
        }
        let context = format!("after the down of {version}");
        assert_same(expected, &db.snapshot().await, &context);
        let applied: Vec<_> = versions.iter().copied().filter(|v| v < version).collect();
        assert_eq!(db.applied().await, applied, "{context}");
    }

    for (version, expected) in &schemas[1..] {
        db.up_to(*version).await;
        let context = format!("after applying {version} again");
        assert_same(expected, &db.snapshot().await, &context);
    }
    assert_eq!(db.applied().await, versions);
}

#[tokio::test]
async fn sqlite_downs_restore_every_version() {
    every_down_restores_the_previous_version(&Sqlite::new().await).await;
}

#[tokio::test]
async fn postgres_downs_restore_every_version() {
    let Some(db) = Postgres::new().await else {
        return;
    };
    every_down_restores_the_previous_version(&db).await;
}

/// The same ups as older binaries embedded them: plain `NNNN_name.sql` files.
fn as_plain_files(migrator: &Migrator) -> Migrator {
    let ups = migrator
        .iter()
        .filter(|m| m.migration_type.is_up_migration())
        .map(|m| Migration {
            migration_type: MigrationType::Simple,
            ..m.clone()
        });
    Migrator::with_migrations(ups.collect())
}

/// Databases created before the files were renamed migrate and revert like
/// any other (`published_migrations_keep_their_description_and_checksum`
/// pins what they recorded).
async fn databases_of_older_binaries_are_accepted(db: &impl Schema) {
    let latest = latest(db.migrator());
    db.up_to(latest).await;
    let expected = db.snapshot().await;
    db.migrate().await;
    let newer: Vec<_> = versions(db.migrator()).into_iter().skip(1).rev().collect();
    assert_eq!(db.revert(1).await, Ok(newer));
    db.migrate().await;
    assert_same(&expected, &db.snapshot().await, "after down and up");
}

#[tokio::test]
async fn sqlite_databases_of_older_binaries_are_accepted() {
    let mut db = Sqlite::new().await;
    db.migrator = as_plain_files(&db.migrator);
    databases_of_older_binaries_are_accepted(&db).await;
}

#[tokio::test]
async fn postgres_databases_of_older_binaries_are_accepted() {
    let Some(mut db) = Postgres::new().await else {
        return;
    };
    db.migrator = as_plain_files(&db.migrator);
    databases_of_older_binaries_are_accepted(&db).await;
}

/// What the previous binary writes.
macro_rules! older_settings {
    ($tenant:literal) => {
        concat!(
            "INSERT INTO business_settings (tenant_id, name, time_zone, currency, locale, \
             slot_step_seconds, buffer_policy, min_advance_seconds, max_advance_seconds, \
             min_notice_seconds, max_active_per_phone) VALUES (",
            $tenant,
            ", 'Luna', 'UTC', 'EUR', 'es-ES', 900, 'may_exceed_closing', 0, 3600, 0, 2)"
        )
    };
}

/// Settings from before the emails, or saved by the previous binary after the
/// migration, send none. `$one` and `$two` are tenants.
macro_rules! settings_without_emails {
    ($db:ident, $before:literal, $one:literal, $two:literal, $off:literal) => {
        $db.up_to($before).await;
        for sql in [
            concat!("INSERT INTO tenants (id) VALUES (", $one, "), (", $two, ")"),
            older_settings!($one),
        ] {
            $db.execute(sql).await;
        }
        $db.up_to($before + 1).await;
        $db.execute(older_settings!($two)).await;
        let off: i64 = sqlx::query_scalar(concat!(
            "SELECT COUNT(*) FROM business_settings WHERE email_confirmation = ",
            $off,
            " AND email_rescheduled = ",
            $off,
            " AND email_cancelled = ",
            $off,
            " AND email_reminder_hours IS NULL"
        ))
        .fetch_one($db.pool())
        .await
        .expect("settings");
        assert_eq!(off, 2);

        for (hours, accepted) in [(0, false), (1, true), (168, true), (169, false)] {
            let saved = sqlx::query("UPDATE business_settings SET email_reminder_hours = $1")
                .bind(hours)
                .execute($db.pool())
                .await;
            assert_eq!(saved.is_ok(), accepted, "{hours} h");
        }
        // The settings survive the down.
        assert_eq!($db.revert($before).await, Ok(vec![$before + 1]));
        let kept: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM business_settings")
            .fetch_one($db.pool())
            .await
            .expect("settings");
        assert_eq!(kept, 2);
    };
}

#[tokio::test]
async fn sqlite_older_settings_send_no_emails() {
    let db = Sqlite::new().await;
    settings_without_emails!(
        db,
        3,
        "x'00000000000000000000000000000001'",
        "x'00000000000000000000000000000002'",
        "0"
    );
}

#[tokio::test]
async fn postgres_older_settings_send_no_emails() {
    let Some(db) = Postgres::new().await else {
        return;
    };
    settings_without_emails!(
        db,
        4,
        "'00000000-0000-0000-0000-000000000001'",
        "'00000000-0000-0000-0000-000000000002'",
        "false"
    );
}

/// A configuration from before the panel could change it, or saved by the
/// previous binary after the migration, has the version 0.
macro_rules! settings_without_a_version {
    ($db:ident, $before:literal, $one:literal, $two:literal) => {
        $db.up_to($before).await;
        for sql in [
            concat!("INSERT INTO tenants (id) VALUES (", $one, "), (", $two, ")"),
            older_settings!($one),
        ] {
            $db.execute(sql).await;
        }
        $db.up_to($before + 1).await;
        $db.execute(older_settings!($two)).await;
        let count = "SELECT COUNT(*) FROM business_settings WHERE config_version = 0";
        let zero: i64 = sqlx::query_scalar(count)
            .fetch_one($db.pool())
            .await
            .expect("settings");
        assert_eq!(zero, 2);
        // The settings survive the down.
        assert_eq!($db.revert($before).await, Ok(vec![$before + 1]));
        let kept: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM business_settings")
            .fetch_one($db.pool())
            .await
            .expect("settings");
        assert_eq!(kept, 2);
    };
}

#[tokio::test]
async fn sqlite_older_configurations_have_the_version_zero() {
    let db = Sqlite::new().await;
    settings_without_a_version!(
        db,
        5,
        "x'00000000000000000000000000000001'",
        "x'00000000000000000000000000000002'"
    );
}

#[tokio::test]
async fn postgres_older_configurations_have_the_version_zero() {
    let Some(db) = Postgres::new().await else {
        return;
    };
    settings_without_a_version!(
        db,
        6,
        "'00000000-0000-0000-0000-000000000001'",
        "'00000000-0000-0000-0000-000000000002'"
    );
}
