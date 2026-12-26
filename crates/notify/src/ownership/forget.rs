//! Forgetting a transfer that is done, and the addresses it kept for its notices.

use std::fmt;
use std::sync::Arc;

use tempro_core::{ClaimedJob, Clock, Entropy, FORGET_TRANSFER, ForgetTransfer, OwnershipStore};
use tempro_jobs::{HandlerFuture, JobFailure, JobHandler, JobRegistry, RegistryError};

use super::transfer_of;
use crate::handler::{fresh_job_id, storage_failure};

/// Removes the addresses of the transfers that are done. It sends nothing, so
/// it works without a mail server too: there may have been one before.
pub struct ForgetTransfers<S> {
    store: S,
    clock: Arc<dyn Clock>,
    entropy: Arc<dyn Entropy>,
}

impl<S> fmt::Debug for ForgetTransfers<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ForgetTransfers").finish_non_exhaustive()
    }
}

impl<S: OwnershipStore + 'static> ForgetTransfers<S> {
    /// Removes from `store`.
    pub fn new(store: S, clock: Arc<dyn Clock>, entropy: Arc<dyn Entropy>) -> Self {
        Self {
            store,
            clock,
            entropy,
        }
    }

    /// Adds the handler.
    ///
    /// # Errors
    /// [`RegistryError::Duplicate`] when the kind has a handler.
    pub fn register(self, registry: &mut JobRegistry) -> Result<(), RegistryError> {
        registry.register(FORGET_TRANSFER, Arc::new(self))
    }

    async fn run(&self, job: &ClaimedJob) -> Result<(), JobFailure> {
        let request = ForgetTransfer {
            tenant: job.tenant,
            transfer: transfer_of(job)?,
            next: fresh_job_id(&*self.entropy)?,
            now: self.clock.now(),
        };
        let later = self.store.forget_transfer(request).await;
        if let Some(next_run) = later.map_err(|error| storage_failure(&error))? {
            tracing::info!(%next_run, "a transfer is not forgotten yet: a notice is unfinished");
        }
        Ok(())
    }
}

impl<S: OwnershipStore + 'static> JobHandler for ForgetTransfers<S> {
    fn handle<'a>(&'a self, job: &'a ClaimedJob) -> HandlerFuture<'a> {
        Box::pin(self.run(job))
    }
}
