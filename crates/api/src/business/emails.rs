//! The emails that a command leaves in the job queue.

use jiff::Timestamp;
use tempro_core::{BookingChange, BookingId, Customer, NewJob};
use uuid::{Builder, Uuid};

use super::BusinessApi;
use crate::error::ApiError;

impl<S> BusinessApi<S> {
    /// The jobs to store with the command that makes `change`.
    pub(super) fn email_jobs(
        &self,
        customer: &Customer,
        booking: BookingId,
        change: BookingChange,
        now: Timestamp,
    ) -> Result<Vec<NewJob>, ApiError> {
        if !self.emails || customer.email.is_none() {
            return Ok(Vec::new());
        }
        let jobs = change.email_jobs(booking, now, self.random_ids()?);
        jobs.map_err(|error| ApiError::internal(&error))
    }

    /// 32 bytes that nobody can guess.
    pub(super) fn random(&self) -> Result<[u8; 32], ApiError> {
        let random = self.entropy.random();
        random.map_err(|error| ApiError::internal(&error))
    }

    /// Two fresh identifiers.
    pub(super) fn random_ids(&self) -> Result<[Uuid; 2], ApiError> {
        let random = self.random()?;
        Ok([0, 16].map(|half| {
            let bytes = core::array::from_fn(|i| random[half + i]);
            Builder::from_random_bytes(bytes).into_uuid()
        }))
    }
}
