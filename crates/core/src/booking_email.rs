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
use crate::email_preferences::{EmailPreferences, ReminderLead};
use crate::ids::{BookingId, JobId};
use crate::job::{JobError, JobKind, JobPayload, NewJob};
use crate::ports::EntryStatus;

/// How much earlier than its lead a reminder may still be sent: the times of
/// jobs are whole seconds, and clocks are corrected now and then.
pub const REMINDER_TOLERANCE: SignedDuration = SignedDuration::from_mins(1);

/// How much time must be left for a reminder that comes late, because it was
/// held up or the appointment moved closer: with less it is no use. Half of the
/// shortest lead, whatever the lead is now: a job keeps the time of the lead it
/// was stored for, and a longer one must not make it late.
pub const REMINDER_MIN_NOTICE: SignedDuration = SignedDuration::from_mins(30);

/// How many emails of [`BookingEmail::LIMITED`] one address gets from one
/// business within [`NEWS_PERIOD`]. Whoever books may give the address of
/// somebody else, and move the booking, or book and cancel, again and again.
pub const NEWS_LIMIT: u32 = 20;

/// The period of [`NEWS_LIMIT`].
pub const NEWS_PERIOD: SignedDuration = SignedDuration::from_hours(24);

/// The name of the booking in the payload of the jobs.
pub const BOOKING_ID_FIELD: &str = "booking_id";

/// With the default waits between attempts, whose random part takes away up to
/// half, an email is given up after two and a half to five hours.
const MAX_ATTEMPTS: NonZeroU32 = NonZeroU32::MIN.saturating_add(11);

/// An email to the customer of a booking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BookingEmail {
    /// The booking was made.
    Confirmation,
    /// The appointment is near, as near as the business chose.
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
    /// The business does not send this email, or not any more.
    TurnedOff,
    /// The booking is cancelled, and the email is about keeping it.
    Cancelled,
    /// The email says that the booking is cancelled, and it is not.
    NotCancelled,
    /// The appointment began.
    Started,
    /// It moved to a later start, or the business reminds closer to it now.
    /// Another job was stored for the right time.
    TooEarly,
    /// Too little time is left: less than [`REMINDER_MIN_NOTICE`].
    TooLate,
    /// Another job already reminded of the same start.
    AlreadyReminded,
    /// The address got [`NEWS_LIMIT`] emails already.
    TooMany,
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

    /// Those that count towards [`NEWS_LIMIT`] and stop there: whoever has the
    /// booking causes them at will. A start has one reminder, however often
    /// the booking changes.
    pub const LIMITED: [Self; 3] = [Self::Confirmation, Self::Rescheduled, Self::Cancelled];

    /// Whether it is one of [`LIMITED`](Self::LIMITED).
    #[must_use]
    pub fn is_limited(self) -> bool {
        Self::LIMITED.contains(&self)
    }

    /// Whether to send it at `now`, given the booking and the preferences of
    /// the business as they are then.
    ///
    /// # Errors
    /// The [`EmailSkip`] that says why not.
    pub fn check(
        self,
        booking: &BookingDetails,
        preferences: &EmailPreferences,
        now: Timestamp,
    ) -> Result<(), EmailSkip> {
        if booking.customer.email.is_none() {
            return Err(EmailSkip::NoAddress);
        }
        if !preferences.allows(self) {
            return Err(EmailSkip::TurnedOff);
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
        let left = start.duration_since(now);
        match (self, preferences.reminder) {
            (Self::Reminder, Some(lead)) if left > lead.duration() + REMINDER_TOLERANCE => {
                Err(EmailSkip::TooEarly)
            }
            (Self::Reminder, _) if left < REMINDER_MIN_NOTICE => Err(EmailSkip::TooLate),
            _ => Ok(()),
        }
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

/// The job that reminds of an appointment at `start`, or `None` when it would
/// be due already: a job that is due at once could store the next one, forever.
///
/// # Errors
/// None in practice: the payload has a valid field name.
pub fn reminder_job(
    id: JobId,
    booking: BookingId,
    start: Timestamp,
    lead: ReminderLead,
    now: Timestamp,
) -> Result<Option<NewJob>, JobError> {
    let due = start.checked_sub(lead.duration()).ok();
    due.filter(|due| *due > now)
        .map(|due| BookingEmail::Reminder.job(id, booking, due))
        .transpose()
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
    /// The jobs to store with the command that makes the change, of those the
    /// business wants: the news, due at once, and a reminder unless the
    /// appointment is too close for one. `ids` are fresh random identifiers;
    /// the second is for the reminder.
    ///
    /// Only for a booking with an email and where emails can be sent.
    ///
    /// # Errors
    /// None in practice: the payload has a valid field name.
    pub fn email_jobs(
        self,
        booking: BookingId,
        preferences: &EmailPreferences,
        now: Timestamp,
        ids: [Uuid; 2],
    ) -> Result<Vec<NewJob>, JobError> {
        let (news, start) = match self {
            Self::Booked(start) => (BookingEmail::Confirmation, Some(start)),
            Self::Rescheduled(start) => (BookingEmail::Rescheduled, Some(start)),
            Self::Cancelled => (BookingEmail::Cancelled, None),
        };
        let [news_id, reminder_id] = ids.map(JobId::new);
        let mut jobs = Vec::new();
        if preferences.allows(news) {
            jobs.push(news.job(news_id, booking, now)?);
        }
        if let (Some(start), Some(lead)) = (start, preferences.reminder) {
            jobs.extend(reminder_job(reminder_id, booking, start, lead, now)?);
        }
        Ok(jobs)
    }
}
