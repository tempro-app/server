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
//!   security scopes every transaction to its tenant.
//!
//! Both implement [`tempro_core::BookingStore`], [`tempro_core::BlockStore`],
//! [`tempro_core::AgendaReader`] and [`tempro_core::StaffRegistry`]. The
//! command flows (claim the idempotency key, lock, reload, re-validate with
//! `check_start`, write behind the guard, store the response) are written once
//! and shared by both adapters.

mod backend;
mod engine;
mod error;
mod migrations;
mod postgres;
mod session;
mod sqlite;

pub use backend::{Backend, BackendError};
pub use migrations::{RevertError, schema_version};
pub use postgres::{PostgresStore, migrate_postgres, revert_postgres};
pub use sqlite::{BUSY_TIMEOUT, SqliteStore, revert_sqlite};
