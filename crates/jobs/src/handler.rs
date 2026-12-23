//! What runs a job, and how it is found.

use std::collections::BTreeMap;
use std::fmt;
use std::pin::Pin;
use std::sync::Arc;

use tempro_core::{ClaimedJob, JobErrorCode, JobKind};

/// Why an attempt failed. The code is stored and logged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobFailure {
    /// Trying again later can work.
    Retry(JobErrorCode),
    /// It never will: the job is given up at once.
    Permanent(JobErrorCode),
}

/// The answer of a [`JobHandler`].
pub type HandlerFuture<'a> = Pin<Box<dyn Future<Output = Result<(), JobFailure>> + Send + 'a>>;

/// Does the work of one kind of job.
///
/// It may run more than once for the same job (see the crate documentation)
/// and is dropped at an await point when it takes too long. Its logs carry
/// the job already; they must not show personal data, and neither must the
/// message of a panic, which goes to the standard error output.
pub trait JobHandler: Send + Sync {
    /// Runs one attempt.
    fn handle<'a>(&'a self, job: &'a ClaimedJob) -> HandlerFuture<'a>;
}

/// Why a handler was not registered.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RegistryError {
    /// The kind has a handler.
    #[error("the job kind `{0}` already has a handler")]
    Duplicate(JobKind),
}

/// The handlers of a worker by kind. Jobs of other kinds stay in the queue.
#[derive(Clone, Default)]
pub struct JobRegistry {
    handlers: BTreeMap<JobKind, Arc<dyn JobHandler>>,
}

impl JobRegistry {
    /// Adds the handler of a kind.
    ///
    /// # Errors
    /// [`RegistryError::Duplicate`]; the first one stays.
    pub fn register(
        &mut self,
        kind: JobKind,
        handler: Arc<dyn JobHandler>,
    ) -> Result<(), RegistryError> {
        if self.handlers.contains_key(&kind) {
            return Err(RegistryError::Duplicate(kind));
        }
        self.handlers.insert(kind, handler);
        Ok(())
    }

    /// Whether there is nothing to run.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.handlers.is_empty()
    }

    pub(crate) fn kinds(&self) -> Vec<JobKind> {
        self.handlers.keys().cloned().collect()
    }

    pub(crate) fn get(&self, kind: &JobKind) -> Option<Arc<dyn JobHandler>> {
        self.handlers.get(kind).cloned()
    }
}

impl fmt::Debug for JobRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set().entries(self.handlers.keys()).finish()
    }
}
