//! Emails about bookings, sent over SMTP by the job queue.
//!
//! - [`BookingEmails`] has the handlers of the jobs: each one reads the
//!   booking as it is now, decides whether the email still makes sense, writes
//!   it and hands it to an [`EmailSender`].
//! - [`SmtpSender`] is that sender.
//!
//! An email can arrive twice: a job runs at least once, and a mail server may
//! take a message without its answer reaching us. The repetition has the same
//! `Message-ID`, which most mail programs show once.
//!
//! What is written to the logs never includes an address, a link, a name or an
//! answer of the mail server, which may quote them.
//!
//! [`EmailSender`]: tempro_core::EmailSender

#![warn(missing_docs)]

mod calendar;
mod content;
mod handler;
mod smtp;
#[cfg(test)]
mod testing;

pub use handler::BookingEmails;
pub use smtp::{Credentials, SetupError, SmtpSender, SmtpSettings, SmtpTls};
