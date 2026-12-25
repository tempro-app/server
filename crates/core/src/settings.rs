//! The settings a business changes from its panel, and their limits.
//!
//! Like those of [`crate::configuration`], the limits hold for what is written
//! from the panel. What was stored before they existed still loads and works.

#[cfg(test)]
mod tests;

use jiff::SignedDuration;

use crate::availability::BookingPolicy;
use crate::booking::CustomerPolicy;
use crate::business::{BusinessSettings, DisplayName, Locale};
use crate::configuration::{LimitError, within};
use crate::email_preferences::EmailPreferences;

/// The shortest slot step. Availability tries every step of every day it is
/// asked about, for every professional.
pub const MIN_SLOT_STEP: SignedDuration = SignedDuration::from_mins(5);
/// The longest slot step.
pub const MAX_SLOT_STEP: SignedDuration = SignedDuration::from_hours(4);
/// How far ahead a customer may book at most: a whole leap year.
pub const MAX_ADVANCE: SignedDuration = SignedDuration::from_hours(366 * 24);
/// The longest notice to cancel or move a booking. As long as
/// [`MAX_ADVANCE`], so a business may let nobody do it online.
pub const MAX_NOTICE: SignedDuration = MAX_ADVANCE;
/// The most future active bookings a business may let one phone hold.
pub const MAX_ACTIVE_PER_PHONE: u32 = 50;

/// Everything of [`BusinessSettings`] that the panel replaces at once.
///
/// Neither the slug, which is in links and printed codes, nor the time zone and
/// the currency: another one would give every schedule and every price another
/// meaning. The opening hours have a change of their own.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingsChange {
    /// The public name.
    pub name: DisplayName,
    /// The language to talk to customers in.
    pub locale: Locale,
    /// Grid, buffer policy and booking window.
    pub booking_policy: BookingPolicy,
    /// What customers may do on their own.
    pub customer_policy: CustomerPolicy,
    /// Which emails customers get. None is a choice too.
    pub emails: EmailPreferences,
}

impl SettingsChange {
    /// Checks every limit.
    ///
    /// # Errors
    /// [`LimitError`].
    pub fn check(&self) -> Result<(), LimitError> {
        let (booking, customer) = (&self.booking_policy, &self.customer_policy);
        within(
            (MIN_SLOT_STEP..=MAX_SLOT_STEP).contains(&booking.step()),
            LimitError::SlotStepOutOfRange,
        )?;
        // The minimum advance is never longer than the maximum one.
        within(
            booking.max_advance() <= MAX_ADVANCE,
            LimitError::AdvanceTooLong,
        )?;
        within(
            customer.min_notice() <= MAX_NOTICE,
            LimitError::NoticeTooLong,
        )?;
        within(
            customer.max_active_per_phone() <= MAX_ACTIVE_PER_PHONE,
            LimitError::PhoneLimitTooHigh,
        )
    }

    /// Whether a booking that was checked against the `stored` settings has to
    /// be checked again. The name, the language and the emails decide nothing
    /// about it.
    #[must_use]
    pub fn affects_bookings(&self, stored: &BusinessSettings) -> bool {
        self.booking_policy != stored.booking_policy
            || self.customer_policy != stored.customer_policy
    }

    /// The `stored` settings with this change made.
    #[must_use]
    pub fn apply_to(self, stored: BusinessSettings) -> BusinessSettings {
        BusinessSettings {
            name: self.name,
            locale: self.locale,
            booking_policy: self.booking_policy,
            customer_policy: self.customer_policy,
            emails: self.emails,
            ..stored
        }
    }
}
