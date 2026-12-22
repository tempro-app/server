//! The worker of the job queue: takes due jobs from the database and runs
//! their handlers.
//!
//! The queue itself is the port [`tempro_core::JobQueue`], implemented by
//! `tempro-storage` on SQLite and PostgreSQL. This crate only depends on the
//! port.
//!
//! # Delivery is at least once
//!
//! A job is deleted after its handler succeeded. If the process stops, or the
//! database is lost, between the two, the job runs again. So a handler:
//!
//! - passes [`tempro_core::ClaimedJob::id`], the same in every attempt, as the
//!   idempotency key of whatever it calls, or checks whether the work is
//!   already done;
//! - reads the current rows by the identifiers of the payload, because the job
//!   may run much later than it was stored.
//!
//! There is no order between jobs, and one that waits for a retry does not
//! hold back the others.
//!
//! # Failures
//!
//! A handler returns `Ok`, [`JobFailure::Retry`] or [`JobFailure::Permanent`].
//! Taking too long and panicking count as `Retry`. A retry waits according to
//! the [`tempro_core::RetryPolicy`]; after the last attempt the job is kept
//! as failed. An attempt counts when it starts, so a job that takes the
//! process down with it is given up too.
//!
//! **Panics are only isolated where they unwind.** The release profile of
//! this workspace aborts: there, a panic ends the process, and the job runs
//! again when its lease ends, up to its last attempt.
//!
//! # Limits
//!
//! - Handlers must not block the thread: one that never awaits cannot be
//!   stopped by the time limit.
//! - Leases compare the clocks of the processes. If they differ by more than
//!   the time a job has left, two workers may run it at once; only the last
//!   one to claim it can settle it.

mod handler;
mod settings;
mod worker;

pub use handler::{HandlerFuture, JobFailure, JobHandler, JobRegistry, RegistryError};
pub use settings::{LEASE_MARGIN, SettingsError, WorkerOptions, WorkerSettings};
pub use worker::{PANIC, TIMEOUT, Worker};
