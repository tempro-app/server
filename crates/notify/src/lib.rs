//! Emails sent over SMTP by the job queue: about bookings, the codes to sign in
//! to the panel, and about the transfer of a business to another owner.
//!
//! - [`BookingEmails`] has the handlers of the jobs: each one reads the
//!   booking as it is now, decides whether the email still makes sense, writes
//!   it and hands it to an [`EmailSender`].
//! - [`SignInEmails`] has the one that makes a code and sends it to a member.
//! - [`OwnershipEmails`] has those that tell both owners about a transfer.
//! - [`ForgetTransfers`] removes the addresses kept for them. It sends nothing.
//! - [`SmtpSender`] is that sender.
//!
//! An email can arrive twice: a job runs at least once, and a mail server may
//! take a message without its answer reaching us. The repetition of
//! an email about a booking or a transfer has the same `Message-ID`, which most
//! mail programs show once. That of a code to sign in is another message, with another code.
//!
//! What is written to the logs never includes an address, a link, a code, a name or an
//! answer of the mail server, which may quote them.
//!
//! [`EmailSender`]: tempro_core::EmailSender

#![warn(missing_docs)]

mod calendar;
mod content;
mod handler;
mod ownership;
mod sign_in;
mod smtp;
#[cfg(test)]
mod testing;

pub use handler::BookingEmails;
pub use ownership::{ForgetTransfers, OwnershipEmails};
pub use sign_in::SignInEmails;
pub use smtp::{Credentials, SetupError, SmtpSender, SmtpSettings, SmtpTls};
