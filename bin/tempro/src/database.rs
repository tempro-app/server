//! Opening the configured database: migrations and the storage adapter.
//!
//! - SQLite: the parent directory of the file is created if missing, and the
//!   embedded migrations run on the same connection pool.
//! - PostgreSQL: migrations run as the schema owner
//!   (`migration_database_url`, falling back to `database_url`); the
//!   application then connects with `database_url`, which should be a member
//!   of the non-owner `tempro_app` role so row-level security holds.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context as _;
use tempro_core::PreviousOwner;
use tempro_storage::{
    Backend, PostgresStore, SqliteStore, migrate_postgres, revert_postgres, revert_sqlite,
};

use crate::config::Config;
use crate::demo::{self, Seeded};
use crate::owner;

/// Connections per pool. A request holds one only while it runs a statement
/// or a short transaction, and two servers overlap during a deployment, so
/// this stays far below the default limit of PostgreSQL (100).
const MAX_CONNECTIONS: u32 = 10;

/// How long [`Database::close`] waits for the connections in use.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(1);

/// An open storage adapter for the configured backend.
#[derive(Debug)]
pub(crate) enum Database {
    /// Embedded SQLite file.
    Sqlite(SqliteStore),
    /// PostgreSQL server.
    Postgres(PostgresStore),
}

/// Whether [`open`] applies pending migrations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Migrations {
    Apply,
    Skip,
}

/// Opens the database of `config`, applying migrations first when asked.
///
/// # Errors
/// An unsupported URL, a failed connection or a failed migration. Messages
/// never contain the connection URL.
pub(crate) async fn open(config: &Config, migrations: Migrations) -> anyhow::Result<Database> {
    let url = config.database_url.expose();
    let backend: Backend = url.parse()?;
    match backend {
        Backend::Sqlite => {
            if let Some(dir) = sqlite_parent_dir(url) {
                std::fs::create_dir_all(&dir).with_context(|| {
                    format!("creating the database directory {}", dir.display())
                })?;
            }
            let store = SqliteStore::connect(url, MAX_CONNECTIONS)
                .await
                .context("opening the SQLite database")?;
            if migrations == Migrations::Apply {
                store.migrate().await.context("migrating SQLite")?;
                tracing::info!(?backend, "database migrations applied");
            }
            Ok(Database::Sqlite(store))
        }
        Backend::Postgres => {
            if migrations == Migrations::Apply {
                migrate_postgres(owner_url(config))
                    .await
                    .context("migrating PostgreSQL (as the schema owner)")?;
                tracing::info!(?backend, "database migrations applied");
            }
            let store = PostgresStore::connect(url, MAX_CONNECTIONS)
                .await
                .context("connecting to PostgreSQL")?;
            Ok(Database::Postgres(store))
        }
    }
}

/// The PostgreSQL URL migrations run with: the owner of the schema.
fn owner_url(config: &Config) -> &str {
    config
        .migration_database_url
        .as_ref()
        .unwrap_or(&config.database_url)
        .expose()
}

/// The schema version this binary migrates the backend of `config` to. Does
/// not open the database.
///
/// # Errors
/// An unsupported URL.
pub(crate) fn schema_version(config: &Config) -> anyhow::Result<i64> {
    let backend: Backend = config.database_url.expose().parse()?;
    Ok(tempro_storage::schema_version(backend))
}

/// Reverts every applied migration newer than `target`, as the schema owner.
/// Data written since those migrations is lost.
///
/// # Errors
/// An unsupported URL, or a refused or failed revert. Messages never contain
/// the connection URL.
pub(crate) async fn revert(config: &Config, target: i64) -> anyhow::Result<()> {
    let backend: Backend = config.database_url.expose().parse()?;
    let reverted = match backend {
        Backend::Sqlite => revert_sqlite(config.database_url.expose(), target)
            .await
            .context("reverting SQLite")?,
        Backend::Postgres => revert_postgres(owner_url(config), target)
            .await
            .context("reverting PostgreSQL (as the schema owner)")?,
    };
    if reverted.is_empty() {
        tracing::info!(?backend, target, "no newer migrations to revert");
    } else {
        tracing::warn!(?backend, target, ?reverted, "database migrations reverted");
    }
    Ok(())
}

impl Database {
    /// Inserts the demo business if missing (see [`demo`]).
    ///
    /// # Errors
    /// Any storage failure.
    pub(crate) async fn seed_demo(&self) -> anyhow::Result<Seeded> {
        let seeded = match self {
            Self::Sqlite(store) => demo::seed(store).await,
            Self::Postgres(store) => demo::seed(store).await,
        }
        .context("seeding demo data")?;
        tracing::info!(
            tenant = %demo::DEMO_TENANT.as_uuid(),
            tenant_created = seeded.tenant_created,
            staff_created = seeded.staff_created,
            configured = seeded.configured,
            owner_created = seeded.owner_created,
            slug = demo::DEMO_SLUG,
            "demo data ready"
        );
        Ok(seeded)
    }

    /// Adds the first owner of a business (see [`owner`]).
    ///
    /// # Errors
    /// Says what is wrong with the business or the email.
    pub(crate) async fn add_owner(&self, business: &str, email: &str) -> anyhow::Result<()> {
        match self {
            Self::Sqlite(store) => owner::add(store, business, email).await,
            Self::Postgres(store) => owner::add(store, business, email).await,
        }?;
        tracing::info!(business, "owner added: they can sign in to the panel");
        Ok(())
    }

    /// Makes `email` the owner of a business that has another one (see
    /// [`owner`]). `emails` says whether this command has the settings of a mail
    /// server: only then it leaves the notices for the worker of the server.
    ///
    /// # Errors
    /// Says what is wrong with the business or the email.
    pub(crate) async fn transfer(
        &self,
        business: &str,
        email: &str,
        previous: PreviousOwner,
        emails: bool,
    ) -> anyhow::Result<()> {
        match self {
            Self::Sqlite(store) => owner::transfer(store, business, email, previous, emails).await,
            Self::Postgres(store) => {
                owner::transfer(store, business, email, previous, emails).await
            }
        }?;
        tracing::info!(business, "the business has a new owner");
        if emails {
            tracing::info!(
                "the worker of the server, if it has a mail server, emails the new owner and the \
                 previous one"
            );
        } else {
            tracing::warn!(
                "no mail server (TEMPRO_SMTP__HOST): neither the new owner nor the previous one \
                 gets an email about it"
            );
        }
        Ok(())
    }

    /// Closes the connections, giving those in use [`CLOSE_TIMEOUT`]: a
    /// request stuck in the database must not keep the process alive.
    pub(crate) async fn close(self) {
        let closing = async {
            match self {
                Self::Sqlite(store) => store.close().await,
                Self::Postgres(store) => store.close().await,
            }
        };
        if tokio::time::timeout(CLOSE_TIMEOUT, closing).await.is_err() {
            tracing::warn!("dropping database connections still in use");
        }
    }
}

/// The directory that must exist for a file-backed SQLite `url`, or `None`
/// for in-memory databases and files in the working directory.
fn sqlite_parent_dir(url: &str) -> Option<PathBuf> {
    let (_, rest) = url.split_once(':')?;
    let rest = rest.strip_prefix("//").unwrap_or(rest);
    let path = rest.split(['?', '#']).next().unwrap_or_default();
    if path.is_empty() || path == ":memory:" {
        return None;
    }
    PathBuf::from(path)
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::Path;

    use uuid::Uuid;

    use super::*;
    use crate::config::DatabaseUrl;

    /// A migrated SQLite database in its own temporary directory, removed on
    /// drop.
    pub(crate) struct TempSqlite {
        pub(crate) store: SqliteStore,
        dir: PathBuf,
    }

    impl TempSqlite {
        pub(crate) async fn new() -> Self {
            let dir = temp_dir();
            let config = sqlite_config(&dir.join("tempro.db"));
            let Database::Sqlite(store) = open(&config, Migrations::Apply).await.expect("open")
            else {
                panic!("expected SQLite");
            };
            Self { store, dir }
        }
    }

    impl Drop for TempSqlite {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn temp_dir() -> PathBuf {
        std::env::temp_dir().join(format!("tempro-bin-{}", Uuid::new_v4()))
    }

    fn sqlite_config(file: &Path) -> Config {
        // Forward slashes keep Windows drive paths valid inside the URL.
        let path = file.to_string_lossy().replace('\\', "/");
        Config {
            database_url: DatabaseUrl::from(format!("sqlite://{path}?mode=rwc").as_str()),
            ..Config::default()
        }
    }

    #[test]
    fn migrations_run_as_the_owner_when_there_is_one() {
        let mut config = Config {
            database_url: DatabaseUrl::from("postgres://app@db/tempro"),
            ..Config::default()
        };
        assert_eq!(owner_url(&config), "postgres://app@db/tempro");
        config.migration_database_url = Some(DatabaseUrl::from("postgres://owner@db/tempro"));
        assert_eq!(owner_url(&config), "postgres://owner@db/tempro");
    }

    #[test]
    fn sqlite_parent_dirs() {
        let dir = |url: &str| sqlite_parent_dir(url).map(|p| p.to_string_lossy().into_owned());
        assert_eq!(
            dir("sqlite://data/tempro.db?mode=rwc").as_deref(),
            Some("data")
        );
        assert_eq!(dir("sqlite:///data/tempro.db").as_deref(), Some("/data"));
        assert_eq!(dir("sqlite:data/sub/t.db").as_deref(), Some("data/sub"));
        assert_eq!(dir("sqlite://tempro.db"), None);
        assert_eq!(dir("sqlite::memory:"), None);
        assert_eq!(dir("sqlite://"), None);
    }

    #[tokio::test]
    async fn open_creates_the_directory_and_migrates() {
        let root = temp_dir();
        let config = sqlite_config(&root.join("nested").join("tempro.db"));

        let db = open(&config, Migrations::Apply).await.expect("open");
        // Migrated: the demo data can be written.
        let seeded = db.seed_demo().await.expect("seed");
        assert!(seeded.tenant_created);
        db.close().await;

        assert!(root.join("nested").join("tempro.db").is_file());
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn closing_does_not_wait_for_a_stuck_request() {
        let db = TempSqlite::new().await;
        let _stuck = db.store.pool().acquire().await.expect("connection");
        let closing = Database::Sqlite(db.store.clone()).close();
        tokio::time::timeout(Duration::from_secs(5), closing)
            .await
            .expect("closing is bounded");
    }

    #[tokio::test]
    async fn skipping_migrations_leaves_the_schema_alone() {
        let root = temp_dir();
        let config = sqlite_config(&root.join("tempro.db"));

        let db = open(&config, Migrations::Skip).await.expect("open");
        assert!(
            db.seed_demo().await.is_err(),
            "no tables without migrations"
        );
        db.close().await;
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn unsupported_urls_are_rejected_without_echoing_them() {
        let config = Config {
            database_url: DatabaseUrl::from("mysql://user:s3cr3t-pass@db/tempro"),
            ..Config::default()
        };
        let err = open(&config, Migrations::Apply)
            .await
            .expect_err("unsupported");
        assert!(!format!("{err:#}").contains("s3cr3t-pass"), "{err:#}");
    }
}
