//! Emails sent over SMTP by the job queue: about bookings, and the codes to
//! sign in to the panel.
//!
//! - [`BookingEmails`] has the handlers of the jobs: each one reads the
//!   booking as it is now, decides whether the email still makes sense, writes
//!   it and hands it to an [`EmailSender`].
//! - [`SignInEmails`] has the one that makes a code and sends it to a member.
//! - [`SmtpSender`] is that sender.
//!
//! An email can arrive twice: a job runs at least once, and a mail server may
//! take a message without its answer reaching us. The repetition of
//! an email about a booking has the same `Message-ID`, which most mail programs
//! show once. That of a code to sign in is another message, with another code.
//!
//! What is written to the logs never includes an address, a link, a code, a name or an
//! answer of the mail server, which may quote them.
//!
//! [`EmailSender`]: tempro_core::EmailSender

#![warn(missing_docs)]

mod calendar;
mod content;
mod handler;
mod sign_in;
mod smtp;
#[cfg(test)]
mod testing;

pub use handler::BookingEmails;
pub use sign_in::SignInEmails;
pub use smtp::{Credentials, SetupError, SmtpSender, SmtpSettings, SmtpTls};
