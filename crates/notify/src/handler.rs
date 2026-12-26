//! The jobs that send the emails about a booking.

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use tempro_core::{
    BOOKING_ID_FIELD, BookingEmail, BookingEmailStore, BookingId, BookingLinks, BusinessDirectory,
    ClaimedJob, Clock, DeliveryError, EmailDecision, EmailRequest, EmailSender, Entropy,
    JobErrorCode, JobId, ManageToken, StorageError,
};
use tempro_jobs::{HandlerFuture, JobFailure, JobHandler, JobRegistry, RegistryError};
use uuid::{Builder, Uuid};

use crate::content::Draft;
use crate::smtp::CONTENT;

/// The job does not say what it is about.
pub(crate) const PAYLOAD: JobErrorCode = JobErrorCode::new("email_payload");
/// The database did not answer, or the answer makes no sense.
pub(crate) const STORAGE: JobErrorCode = JobErrorCode::new("email_storage");
/// The business has no settings.
pub(crate) const BUSINESS: JobErrorCode = JobErrorCode::new("email_business");
/// No token or identifier could be created.
pub(crate) const ENTROPY: JobErrorCode = JobErrorCode::new("email_entropy");

/// Sends the emails about bookings, one handler for each [`BookingEmail`].
pub struct BookingEmails<S> {
    store: S,
    sender: Arc<dyn EmailSender>,
    links: Arc<dyn BookingLinks>,
    clock: Arc<dyn Clock>,
    entropy: Arc<dyn Entropy>,
}

impl<S> fmt::Debug for BookingEmails<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BookingEmails").finish_non_exhaustive()
    }
}

impl<S: BookingEmailStore + BusinessDirectory + 'static> BookingEmails<S> {
    /// Reads from `store` and sends with `sender`.
    pub fn new(
        store: S,
        sender: Arc<dyn EmailSender>,
        links: Arc<dyn BookingLinks>,
        clock: Arc<dyn Clock>,
        entropy: Arc<dyn Entropy>,
    ) -> Self {
        Self {
            store,
            sender,
            links,
            clock,
            entropy,
        }
    }

    /// Adds the handler of every email.
    ///
    /// # Errors
    /// [`RegistryError::Duplicate`] when one of the kinds has a handler.
    pub fn register(self, registry: &mut JobRegistry) -> Result<(), RegistryError> {
        let emails = Arc::new(self);
        for email in BookingEmail::ALL {
            let emails = Arc::clone(&emails);
            registry.register(email.job_kind(), Arc::new(Handler { email, emails }))?;
        }
        Ok(())
    }

    /// 32 bytes that nobody can guess.
    fn random(&self) -> Result<[u8; 32], JobFailure> {
        random(&*self.entropy)
    }

    async fn run(&self, email: BookingEmail, job: &ClaimedJob) -> Result<(), JobFailure> {
        let booking = booking_of(job).ok_or(JobFailure::Permanent(PAYLOAD))?;
        let business = self.store.load_business(job.tenant).await;
        let business = business
            .map_err(|error| storage_failure(&error))?
            .ok_or(JobFailure::Permanent(BUSINESS))?;
        let token = ManageToken::from_random(self.random()?);
        let now = self.clock.now();
        let request = EmailRequest {
            tenant: job.tenant,
            booking,
            email,
            job: job.id,
            now,
            next: fresh_job_id(&*self.entropy)?,
            token: token.hash(),
        };
        let decision = self.store.prepare_email(request).await;
        let booking = match decision.map_err(|error| storage_failure(&error))? {
            EmailDecision::Send(booking) => booking,
            EmailDecision::Skip(reason) => {
                tracing::info!(?reason, "an email is not sent");
                return Ok(());
            }
        };
        let Some(to) = booking.customer.email.clone() else {
            return Ok(());
        };
        let draft = Draft {
            job: job.id,
            email,
            to,
            booking: &booking,
            business: &business.settings,
            token: email.has_manage_link().then_some(&token),
            now,
        };
        let message = draft.write(&*self.links);
        let message = message.map_err(|_| JobFailure::Permanent(CONTENT))?;
        self.sender.send(&message).await.map_err(delivery_failure)
    }
}

fn random(entropy: &dyn Entropy) -> Result<[u8; 32], JobFailure> {
    let random = entropy.random();
    random.map_err(|_| JobFailure::Retry(ENTROPY))
}

/// The identifier of the job that takes the place of this one.
pub(crate) fn fresh_job_id(entropy: &dyn Entropy) -> Result<JobId, JobFailure> {
    let random = random(entropy)?;
    let bytes = core::array::from_fn(|i| random[i]);
    Ok(JobId::new(Builder::from_random_bytes(bytes).into_uuid()))
}

pub(crate) fn delivery_failure(error: DeliveryError) -> JobFailure {
    match error {
        DeliveryError::Temporary(code) => JobFailure::Retry(code),
        DeliveryError::Permanent(code) => JobFailure::Permanent(code),
    }
}

pub(crate) fn storage_failure(error: &StorageError) -> JobFailure {
    tracing::warn!(%error, "the database failed while a job needed it");
    JobFailure::Retry(STORAGE)
}

struct Handler<S> {
    email: BookingEmail,
    emails: Arc<BookingEmails<S>>,
}

impl<S: BookingEmailStore + BusinessDirectory + 'static> JobHandler for Handler<S> {
    fn handle<'a>(&'a self, job: &'a ClaimedJob) -> HandlerFuture<'a> {
        Box::pin(self.emails.run(self.email, job))
    }
}

fn booking_of(job: &ClaimedJob) -> Option<BookingId> {
    id_in(job, BOOKING_ID_FIELD).map(BookingId::new)
}

/// An identifier in the payload of a job.
pub(crate) fn id_in(job: &ClaimedJob, field: &str) -> Option<Uuid> {
    let ids: BTreeMap<String, Uuid> = serde_json::from_str(job.payload.as_json()).ok()?;
    ids.get(field).copied()
}
