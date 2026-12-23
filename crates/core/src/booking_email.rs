//! The emails about a booking: which ones a command causes, when each is due
//! and whether it still makes sense once its turn comes.
//!
//! An email is a job ([`crate::job`]). It may run late or more than once, and
//! the booking may have changed meanwhile, so whoever sends it reads the
//! booking again and asks [`BookingEmail::check`]. That is why a job is never
//! searched for and removed when the booking changes.

#[cfg(test)]
mod tests;

use std::num::NonZeroU32;

use jiff::{SignedDuration, Timestamp};
use uuid::Uuid;

use crate::booking::BookingDetails;
use crate::ids::{BookingId, JobId};
use crate::job::{JobError, JobKind, JobPayload, NewJob};
use crate::ports::EntryStatus;

/// How long before the start the reminder is due.
pub const REMINDER_LEAD: SignedDuration = SignedDuration::from_hours(24);

/// How much earlier than [`REMINDER_LEAD`] a reminder may still be sent: the
/// times of jobs are whole seconds, and clocks are corrected now and then.
pub const REMINDER_TOLERANCE: SignedDuration = SignedDuration::from_mins(1);

/// The name of the booking in the payload of the jobs.
pub const BOOKING_ID_FIELD: &str = "booking_id";

/// With the default waits between attempts, a mail server can be down for
/// about five hours before an email is given up.
const MAX_ATTEMPTS: NonZeroU32 = NonZeroU32::MIN.saturating_add(11);

/// An email to the customer of a booking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BookingEmail {
    /// The booking was made.
    Confirmation,
    /// The appointment is tomorrow.
    Reminder,
    /// The booking has another start.
    Rescheduled,
    /// The booking was cancelled.
    Cancelled,
}

/// Why an email is not sent. The job is done all the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmailSkip {
    /// There is no such booking.
    NoBooking,
    /// The customer left no email.
    NoAddress,
    /// The booking is cancelled, and the email is about keeping it.
    Cancelled,
    /// The email says that the booking is cancelled, and it is not.
    NotCancelled,
    /// The appointment began.
    Started,
    /// It moved to a later start, which has a reminder of its own.
    TooEarly,
    /// Another job already reminded of the same start.
    AlreadyReminded,
}

impl BookingEmail {
    /// Every email.
    pub const ALL: [Self; 4] = [
        Self::Confirmation,
        Self::Reminder,
        Self::Rescheduled,
        Self::Cancelled,
    ];

    /// The stable name stored with the tokens of the email.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Confirmation => "confirmation",
            Self::Reminder => "reminder",
            Self::Rescheduled => "rescheduled",
            Self::Cancelled => "cancelled",
        }
    }

    /// The kind of its jobs.
    #[must_use]
    pub const fn job_kind(self) -> JobKind {
        JobKind::from_static(match self {
            Self::Confirmation => "booking.confirmation",
            Self::Reminder => "booking.reminder",
            Self::Rescheduled => "booking.rescheduled",
            Self::Cancelled => "booking.cancelled",
        })
    }

    /// Whether it carries a link that manages the booking. A cancelled one
    /// has nothing left to manage.
    #[must_use]
    pub const fn has_manage_link(self) -> bool {
        !matches!(self, Self::Cancelled)
    }

    /// Whether it carries a calendar file: only when the times are news.
    #[must_use]
    pub const fn has_calendar(self) -> bool {
        matches!(self, Self::Confirmation | Self::Rescheduled)
    }

    /// Whether to send it at `now`, given the booking as it is then.
    ///
    /// # Errors
    /// The [`EmailSkip`] that says why not.
    pub fn check(self, booking: &BookingDetails, now: Timestamp) -> Result<(), EmailSkip> {
        if booking.customer.email.is_none() {
            return Err(EmailSkip::NoAddress);
        }
        let cancelled = booking.appointment.status == EntryStatus::Cancelled;
        if cancelled != (self == Self::Cancelled) {
            return Err(if cancelled {
                EmailSkip::Cancelled
            } else {
                EmailSkip::NotCancelled
            });
        }
        let start = booking.appointment.appointment.start();
        if now >= start {
            return Err(EmailSkip::Started);
        }
        let in_time = now
            .checked_add(REMINDER_LEAD + REMINDER_TOLERANCE)
            .is_ok_and(|reach| reach >= start);
        if self == Self::Reminder && !in_time {
            return Err(EmailSkip::TooEarly);
        }
        Ok(())
    }

    fn job(self, id: JobId, booking: BookingId, run_at: Timestamp) -> Result<NewJob, JobError> {
        Ok(NewJob {
            id,
            kind: self.job_kind(),
            payload: JobPayload::of_ids(&[(BOOKING_ID_FIELD, booking.as_uuid())])?,
            run_at,
            max_attempts: MAX_ATTEMPTS,
        })
    }
}

/// A change of a booking that its customer is told about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BookingChange {
    /// It was made, for this start.
    Booked(Timestamp),
    /// It moved to this start.
    Rescheduled(Timestamp),
    /// It was cancelled.
    Cancelled,
}

impl BookingChange {
    /// The jobs to store with the command that makes the change: the news, due
    /// at once, and a reminder unless the appointment is too close for one.
    /// `ids` are fresh random identifiers; the second is for the reminder.
    ///
    /// Only for a booking with an email and where emails can be sent.
    ///
    /// # Errors
    /// None in practice: the payload has a valid field name.
    pub fn email_jobs(
        self,
        booking: BookingId,
        now: Timestamp,
        ids: [Uuid; 2],
    ) -> Result<Vec<NewJob>, JobError> {
        let (news, start) = match self {
            Self::Booked(start) => (BookingEmail::Confirmation, Some(start)),
            Self::Rescheduled(start) => (BookingEmail::Rescheduled, Some(start)),
            Self::Cancelled => (BookingEmail::Cancelled, None),
        };
        let [news_id, reminder_id] = ids.map(JobId::new);
        let mut jobs = vec![news.job(news_id, booking, now)?];
        let due = start.and_then(|start| start.checked_sub(REMINDER_LEAD).ok());
        if let Some(due) = due.filter(|due| *due > now) {
            jobs.push(BookingEmail::Reminder.job(reminder_id, booking, due)?);
        }
        Ok(jobs)
    }
}
