//! Ports for the emails about a booking: preparing one in the database and
//! handing it to a mail server.

use core::fmt;
use core::future::Future;
use core::pin::Pin;

use jiff::Timestamp;

use super::StorageError;
use crate::booking::BookingDetails;
use crate::booking_email::{BookingEmail, EmailSkip};
use crate::business::Slug;
use crate::customer::EmailAddress;
use crate::ids::{BookingId, JobId, TenantId};
use crate::job::JobErrorCode;
use crate::manage_token::{ManageToken, ManageTokenHash};

/// An email about to be sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmailRequest {
    /// The business, which is that of the job.
    pub tenant: TenantId,
    /// The booking it is about.
    pub booking: BookingId,
    /// Which email.
    pub email: BookingEmail,
    /// The job that sends it, the same in every attempt.
    pub job: JobId,
    /// The current instant.
    pub now: Timestamp,
    /// A fresh random identifier, for the job of a reminder that is too early.
    pub next: JobId,
    /// The hash of a fresh token for its manage link. Storage only has the hash
    /// of earlier tokens, so each attempt needs its own. An email without a
    /// link has one that nobody ever sees: it records that the email was sent.
    pub token: ManageTokenHash,
}

/// Whether to send an email.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmailDecision {
    /// Send it, with the booking as it is now. Its token is stored.
    Send(Box<BookingDetails>),
    /// Do not. Nothing was stored, but for the job of a later reminder with
    /// [`EmailSkip::TooEarly`].
    Skip(EmailSkip),
}

/// The bookings, for whoever writes to their customers.
pub trait BookingEmailStore: Send + Sync {
    /// Reads the booking and the preferences of the business, decides with
    /// [`BookingEmail::check`] and stores the token, in one transaction that no
    /// change of the booking and no other email about it can interleave with.
    ///
    /// The token then manages the booking like the one it was made with,
    /// which keeps working, and so do those of earlier emails. A reminder is
    /// skipped when another job stored a token to remind of the same start. One
    /// that is too early stores the job [`reminder_job`](crate::reminder_job)
    /// makes, so moving the booking or changing the lead loses none.
    ///
    /// An email with [`BookingEmail::is_limited`] is skipped when, within
    /// [`NEWS_PERIOD`](crate::NEWS_PERIOD), [`NEWS_LIMIT`](crate::NEWS_LIMIT)
    /// other jobs of the same business stored a token for one of those to the
    /// same address, in upper or lower case. Emails about different bookings
    /// prepared at the same moment may not see each other and exceed it a
    /// little. A job that stored a token is never skipped for this: it was let
    /// through, and only tries again.
    ///
    /// Waits a limited time for a lock held by somebody else.
    ///
    /// # Errors
    /// [`StorageError::Unavailable`] when the lock is not free in time,
    /// [`StorageError::Corrupt`] or a backend failure.
    fn prepare_email(
        &self,
        request: EmailRequest,
    ) -> impl Future<Output = Result<EmailDecision, StorageError>> + Send;
}

/// The addresses an email links to.
pub trait BookingLinks: Send + Sync {
    /// The page where customers book.
    fn booking_page(&self, slug: &Slug) -> String;
    /// The page where the holder of the token manages a booking.
    fn manage_page(&self, slug: &Slug, token: &ManageToken) -> String;
}

/// A written email. `Debug` shows only the job: the rest is personal data and
/// a link or a code that gives access to it.
#[derive(Clone, PartialEq, Eq)]
pub struct EmailMessage {
    /// The job that sends it. The identifier of the message derives from it,
    /// so a repetition is recognisable as the same message. A message whose
    /// repetition says something else has a fresh identifier here.
    pub job: JobId,
    /// Who gets it.
    pub to: EmailAddress,
    /// The name shown as the sender: that of the business, or of the product.
    pub sender_name: String,
    /// The subject.
    pub subject: String,
    /// The body as plain text.
    pub text: String,
    /// The body as HTML.
    pub html: String,
    /// A calendar file to attach.
    pub calendar: Option<String>,
}

impl fmt::Debug for EmailMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EmailMessage")
            .field("job", &self.job)
            .finish_non_exhaustive()
    }
}

/// Why an email was not accepted. The code is stored and logged; what the
/// mail server answered is not part of it, because it may quote the address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryError {
    /// Trying again later can work.
    Temporary(JobErrorCode),
    /// It never will.
    Permanent(JobErrorCode),
}

/// The answer of an [`EmailSender`].
pub type DeliveryFuture<'a> = Pin<Box<dyn Future<Output = Result<(), DeliveryError>> + Send + 'a>>;

/// Hands emails to a mail server.
pub trait EmailSender: Send + Sync {
    /// Sends one email. `Ok` means that the server took it, not that it
    /// arrived. After an error it may have been taken all the same.
    fn send<'a>(&'a self, message: &'a EmailMessage) -> DeliveryFuture<'a>;
}
