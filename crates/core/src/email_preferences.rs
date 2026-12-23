//! Which emails a business sends to its customers, and when it reminds them.

use jiff::SignedDuration;

use crate::booking_email::BookingEmail;

/// Errors raised when choosing emails.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum EmailPreferencesError {
    /// The reminder is too close to the appointment or too far from it.
    #[error("a reminder is sent from 1 to 168 hours before the appointment")]
    ReminderLead,
}

/// How long before the appointment its reminder is due, in whole hours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReminderLead(u8);

impl ReminderLead {
    /// The shortest, in hours.
    pub const MIN_HOURS: u8 = 1;
    /// The longest, in hours: a week.
    pub const MAX_HOURS: u8 = 7 * 24;
    /// The most a late reminder is asked to leave.
    const MAX_NOTICE: SignedDuration = SignedDuration::from_hours(2);

    /// `hours` before the appointment.
    ///
    /// # Errors
    /// [`EmailPreferencesError::ReminderLead`] outside
    /// [`MIN_HOURS`](Self::MIN_HOURS)..=[`MAX_HOURS`](Self::MAX_HOURS).
    pub const fn new(hours: u8) -> Result<Self, EmailPreferencesError> {
        if hours < Self::MIN_HOURS || hours > Self::MAX_HOURS {
            return Err(EmailPreferencesError::ReminderLead);
        }
        Ok(Self(hours))
    }

    /// The hours.
    #[must_use]
    pub const fn hours(self) -> u8 {
        self.0
    }

    /// The same as a duration.
    #[must_use]
    pub fn duration(self) -> SignedDuration {
        SignedDuration::from_hours(self.0.into())
    }

    /// How much time must be left for a reminder that comes late, because it
    /// was held up or the appointment moved closer: half the lead, and never
    /// more than two hours. With less it is no use.
    #[must_use]
    pub fn min_notice(self) -> SignedDuration {
        (self.duration() / 2).min(Self::MAX_NOTICE)
    }
}

/// The emails a business chose to send. None by default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EmailPreferences {
    /// When a booking is made.
    pub confirmation: bool,
    /// When a booking moves.
    pub rescheduled: bool,
    /// When a booking is cancelled.
    pub cancelled: bool,
    /// Before the appointment, if at all.
    pub reminder: Option<ReminderLead>,
}

impl EmailPreferences {
    /// Whether the business sends this email.
    #[must_use]
    pub const fn allows(&self, email: BookingEmail) -> bool {
        match email {
            BookingEmail::Confirmation => self.confirmation,
            BookingEmail::Reminder => self.reminder.is_some(),
            BookingEmail::Rescheduled => self.rescheduled,
            BookingEmail::Cancelled => self.cancelled,
        }
    }

    /// Whether it sends any. Otherwise there is no use for an address.
    #[must_use]
    pub fn any(&self) -> bool {
        BookingEmail::ALL.iter().any(|email| self.allows(*email))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OFF: EmailPreferences = EmailPreferences {
        confirmation: false,
        rescheduled: false,
        cancelled: false,
        reminder: None,
    };

    #[test]
    fn a_lead_is_from_an_hour_to_a_week() {
        for hours in [1, 24, 168] {
            let lead = ReminderLead::new(hours).expect("in range");
            assert_eq!(lead.hours(), hours);
            let duration = SignedDuration::from_hours(hours.into());
            assert_eq!(lead.duration(), duration);
        }
        for hours in [0, 169, u8::MAX] {
            let refused = ReminderLead::new(hours);
            assert_eq!(refused, Err(EmailPreferencesError::ReminderLead));
        }
    }

    #[test]
    fn a_late_reminder_leaves_half_the_lead_up_to_two_hours() {
        for (hours, minutes) in [(1, 30), (3, 90), (4, 120), (5, 120), (168, 120)] {
            let lead = ReminderLead::new(hours).expect("in range");
            let notice = SignedDuration::from_mins(minutes);
            assert_eq!(lead.min_notice(), notice, "{hours} h");
        }
    }

    #[test]
    fn nothing_is_sent_by_default() {
        assert_eq!(EmailPreferences::default(), OFF);
        assert!(!OFF.any());
    }

    #[test]
    fn each_email_is_chosen_on_its_own() {
        let lead = ReminderLead::new(24).ok();
        for (chosen, email) in [
            (
                EmailPreferences {
                    confirmation: true,
                    ..OFF
                },
                BookingEmail::Confirmation,
            ),
            (
                EmailPreferences {
                    reminder: lead,
                    ..OFF
                },
                BookingEmail::Reminder,
            ),
            (
                EmailPreferences {
                    rescheduled: true,
                    ..OFF
                },
                BookingEmail::Rescheduled,
            ),
            (
                EmailPreferences {
                    cancelled: true,
                    ..OFF
                },
                BookingEmail::Cancelled,
            ),
        ] {
            assert!(chosen.any());
            let allowed = BookingEmail::ALL.map(|other| chosen.allows(other));
            assert_eq!(allowed, BookingEmail::ALL.map(|other| other == email));
        }
    }
}
