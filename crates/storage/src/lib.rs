//! Storage adapters implementing the ports defined in `tempro-core`.
//!
//! The same SQL schema runs on SQLite (self-hosted default) and PostgreSQL
//! (cloud and larger self-hosted setups). Driver integration (sqlx) lands with
//! the first repository port.

mod backend;

pub use backend::{Backend, BackendError};
