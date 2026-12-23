//! How a worker works, checked before it starts.

use std::num::NonZeroUsize;
use std::time::Duration;

use tempro_core::RetryPolicy;

/// How long one call to the queue may take. Longer than an adapter may wait
/// for a connection and a lock (20 seconds on SQLite): it only ends calls that
/// a silent network would keep forever.
pub const CALL_TIMEOUT: Duration = Duration::from_secs(25);

/// What a lease must last beyond the time limit of a handler and one storage
/// pause: two calls, so that a result whose first call hangs is still stored
/// before anybody else takes the job.
pub const LEASE_MARGIN: Duration = Duration::from_secs(2 * CALL_TIMEOUT.as_secs());

/// The options of a worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkerOptions {
    /// How often an idle worker looks for due jobs.
    pub poll_interval: Duration,
    /// How many jobs run at a time.
    pub concurrency: NonZeroUsize,
    /// The time limit of one attempt.
    pub handler_timeout: Duration,
    /// How long a claimed job is held. At least `handler_timeout` plus
    /// `storage_pause` plus [`LEASE_MARGIN`]. A job whose process died waits
    /// for this.
    pub lease: Duration,
    /// The pause after an error of the storage.
    pub storage_pause: Duration,
    /// How long running jobs may go on once the worker is told to stop.
    pub shutdown_timeout: Duration,
    /// When failed jobs run again.
    pub retry: RetryPolicy,
}

impl Default for WorkerOptions {
    fn default() -> Self {
        Self {
            poll_interval: Duration::from_secs(2),
            concurrency: NonZeroUsize::MIN.saturating_add(3),
            handler_timeout: Duration::from_mins(1),
            lease: Duration::from_mins(2),
            storage_pause: Duration::from_secs(5),
            shutdown_timeout: Duration::from_secs(20),
            retry: RetryPolicy::default(),
        }
    }
}

impl WorkerOptions {
    /// The end of the lease that is kept to store the result.
    pub(crate) const fn reserve(&self) -> Duration {
        self.storage_pause.saturating_add(LEASE_MARGIN)
    }
}

/// Why options cannot work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SettingsError {
    /// The worker would never pause, or no handler could ever finish.
    #[error("the poll interval, the handler timeout and the storage pause must not be zero")]
    ZeroDuration,
    /// A job could be taken by another worker while it still runs.
    #[error("the lease must outlast the handler timeout and the storage pause by 50 seconds")]
    LeaseTooShort,
}

/// Valid [`WorkerOptions`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkerSettings(WorkerOptions);

impl WorkerSettings {
    /// Checks the options.
    ///
    /// # Errors
    /// [`SettingsError`].
    pub fn new(options: WorkerOptions) -> Result<Self, SettingsError> {
        let pauses = [
            options.poll_interval,
            options.handler_timeout,
            options.storage_pause,
        ];
        if pauses.iter().any(Duration::is_zero) {
            return Err(SettingsError::ZeroDuration);
        }
        if options.lease < options.handler_timeout.saturating_add(options.reserve()) {
            return Err(SettingsError::LeaseTooShort);
        }
        Ok(Self(options))
    }

    pub(crate) const fn get(&self) -> &WorkerOptions {
        &self.0
    }
}
