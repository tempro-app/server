//! Storage adapters implementing the ports defined in `tempro-core`.
//!
//! The same contract runs on SQLite (self-hosted default) and PostgreSQL
//! (cloud and larger self-hosted setups), with one migration directory per
//! backend (`migrations/sqlite`, `migrations/postgres`) embedded with
//! `sqlx::migrate!`. Every migration has an up and a down:
//!
//! - [`SqliteStore`]: single writer through `BEGIN IMMEDIATE`; the overlap
//!   `SELECT` is the guard.
//! - [`PostgresStore`]: an `EXCLUDE` constraint is the guard, row-level
//!   security scopes every transaction to its tenant, except those of the job
//!   worker, which see the jobs of all tenants and no other table, and those
//!   of the sign-in to the panel, which see the memberships of one email.
//!
//! Both implement every storage port of [`tempro_core::ports`]. The
//! command flows (claim the idempotency key, lock, reload, re-validate with
//! `check_start`, write behind the guard, store the response) are written once
//! and shared by both adapters.

mod backend;
mod business_session;
mod configuration_session;
mod email_session;
mod engine;
mod error;
mod job_session;
mod migrations;
mod ownership_session;
mod panel_session;
mod postgres;
mod session;
mod sqlite;
mod team_session;

pub use backend::{Backend, BackendError};
pub use error::ACQUIRE_TIMEOUT;
pub use migrations::{RevertError, schema_version};
// For the tests that explain them.
#[doc(hidden)]
pub use postgres::jobs::CLAIM as POSTGRES_CLAIM;
pub use postgres::{PostgresStore, migrate_postgres, revert_postgres};
#[doc(hidden)]
pub use sqlite::jobs::CLAIM as SQLITE_CLAIM;
pub use sqlite::{BUSY_TIMEOUT, SqliteStore, revert_sqlite};
