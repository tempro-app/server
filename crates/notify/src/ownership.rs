//! The jobs about the transfer of the ownership of a business: an email to
//! each of the two when it is offered and when it is done, and
//! [forgetting](ForgetTransfers) a transfer that is done.
//!
//! They are about the account of a member, like the codes to sign in, so the
//! emails a business chose for its customers do not matter. A job names the
//! transfer only: what to say, and to whom, is read when it runs. An offer that
//! is over by then is not written about.

mod forget;
#[cfg(test)]
mod tests;
mod text;

use std::fmt;
use std::sync::Arc;

use askama::Template;
use tempro_core::{
    ClaimedJob, Clock, EmailMessage, EmailSender, JobId, OwnershipEmail, OwnershipNotice,
    OwnershipNoticeRequest, OwnershipStore, TRANSFER_FIELD, TransferId,
};
use tempro_jobs::{HandlerFuture, JobFailure, JobHandler, JobRegistry, RegistryError};
use tempro_locale::Language;

pub use self::forget::ForgetTransfers;
use self::text::{Words, words};
use crate::handler::{PAYLOAD, delivery_failure, id_in, storage_failure};
use crate::sign_in::PRODUCT;
use crate::smtp::CONTENT;

/// Sends the emails about transfers, one handler for each [`OwnershipEmail`].
pub struct OwnershipEmails<S> {
    store: S,
    sender: Arc<dyn EmailSender>,
    clock: Arc<dyn Clock>,
}

impl<S> fmt::Debug for OwnershipEmails<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OwnershipEmails").finish_non_exhaustive()
    }
}

impl<S: OwnershipStore + 'static> OwnershipEmails<S> {
    /// Reads from `store` and sends with `sender`.
    pub fn new(store: S, sender: Arc<dyn EmailSender>, clock: Arc<dyn Clock>) -> Self {
        Self {
            store,
            sender,
            clock,
        }
    }

    /// Adds the handlers.
    ///
    /// # Errors
    /// [`RegistryError::Duplicate`] when one of the kinds has a handler.
    pub fn register(self, registry: &mut JobRegistry) -> Result<(), RegistryError> {
        let emails = Arc::new(self);
        for email in OwnershipEmail::ALL {
            let emails = Arc::clone(&emails);
            registry.register(email.job_kind(), Arc::new(Handler { email, emails }))?;
        }
        Ok(())
    }

    async fn send(&self, email: OwnershipEmail, job: &ClaimedJob) -> Result<(), JobFailure> {
        let notice = self.store.ownership_notice(OwnershipNoticeRequest {
            tenant: job.tenant,
            transfer: transfer_of(job)?,
            email,
            now: self.clock.now(),
        });
        let Some(notice) = notice.await.map_err(|error| storage_failure(&error))? else {
            tracing::info!("an email about a transfer is not sent: it is over");
            return Ok(());
        };
        let message = write(job.id, email, &notice);
        let message = message.map_err(|_| JobFailure::Permanent(CONTENT))?;
        self.sender.send(&message).await.map_err(delivery_failure)
    }
}

struct Handler<S> {
    email: OwnershipEmail,
    emails: Arc<OwnershipEmails<S>>,
}

impl<S: OwnershipStore + 'static> JobHandler for Handler<S> {
    fn handle<'a>(&'a self, job: &'a ClaimedJob) -> HandlerFuture<'a> {
        Box::pin(self.emails.send(self.email, job))
    }
}

fn transfer_of(job: &ClaimedJob) -> Result<TransferId, JobFailure> {
    let id = id_in(job, TRANSFER_FIELD).ok_or(JobFailure::Permanent(PAYLOAD))?;
    Ok(TransferId::new(id))
}

struct Content {
    language: Language,
    product: &'static str,
    title: String,
    lines: Vec<String>,
    warning: Option<&'static str>,
    reason: String,
}

#[derive(Template)]
#[template(path = "ownership.html")]
struct Html<'a> {
    c: &'a Content,
}

#[derive(Template)]
#[template(path = "ownership.txt", escape = "none")]
struct Plain<'a> {
    c: &'a Content,
}

fn write(
    job: JobId,
    email: OwnershipEmail,
    notice: &OwnershipNotice,
) -> Result<EmailMessage, askama::Error> {
    let language = Language::of_business(&notice.locale);
    let Words {
        title,
        lines,
        warning,
        reason,
    } = words(language, email, notice);
    let content = Content {
        language,
        product: PRODUCT,
        title,
        lines,
        warning,
        reason,
    };
    Ok(EmailMessage {
        job,
        to: notice.parties.addressee(email).address().clone(),
        sender_name: PRODUCT.to_owned(),
        text: Plain { c: &content }.render()?,
        html: Html { c: &content }.render()?,
        subject: content.title,
        calendar: None,
    })
}
