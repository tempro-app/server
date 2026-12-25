//! The JSON of the settings: what is read is what is sent to change them.
//! Without a `Debug`, like the rest of the configuration.

use jiff::SignedDuration;
use serde::{Deserialize, Serialize};
use tempro_core::{
    BookingPolicy, BufferPolicy, BusinessSettings, CustomerPolicy, DisplayName, EmailPreferences,
    Locale, ReminderLead, SettingsChange,
};

use crate::error::ApiError;

const WITHIN_WORKING_HOURS: &str = "within_working_hours";
const MAY_EXCEED_CLOSING: &str = "may_exceed_closing";

/// Every field is required: what a client forgets must not change on its own.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::panel) struct SettingsDto {
    name: String,
    locale: String,
    slot_step_minutes: u32,
    buffer_policy: String,
    min_advance_minutes: u32,
    max_advance_minutes: u32,
    min_notice_minutes: u32,
    max_active_per_phone: u32,
    emails: EmailsDto,
}

/// `reminder_hours` may be `null`, which is no reminder, but not absent.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EmailsDto {
    confirmation: bool,
    rescheduled: bool,
    cancelled: bool,
    #[serde(deserialize_with = "Option::deserialize")]
    reminder_hours: Option<u32>,
}

fn duration(minutes: u32) -> SignedDuration {
    SignedDuration::from_mins(minutes.into())
}

/// Only the operator can store more than fits, which is thousands of years.
fn minutes(duration: SignedDuration) -> u32 {
    u32::try_from(duration.as_mins()).unwrap_or(u32::MAX)
}

impl EmailsDto {
    fn new(emails: EmailPreferences) -> Self {
        Self {
            confirmation: emails.confirmation,
            rescheduled: emails.rescheduled,
            cancelled: emails.cancelled,
            reminder_hours: emails.reminder.map(|lead| lead.hours().into()),
        }
    }

    fn into_preferences(self) -> Result<EmailPreferences, ApiError> {
        let lead = |hours: u32| {
            let hours = u8::try_from(hours).ok();
            let lead = hours.and_then(|hours| ReminderLead::new(hours).ok());
            lead.ok_or(ApiError::INVALID_REMINDER)
        };
        Ok(EmailPreferences {
            confirmation: self.confirmation,
            rescheduled: self.rescheduled,
            cancelled: self.cancelled,
            reminder: self.reminder_hours.map(lead).transpose()?,
        })
    }
}

impl SettingsDto {
    pub(in crate::panel) fn new(settings: &BusinessSettings) -> Self {
        let (booking, customer) = (&settings.booking_policy, &settings.customer_policy);
        Self {
            name: settings.name.as_str().to_owned(),
            locale: settings.locale.as_str().to_owned(),
            slot_step_minutes: minutes(booking.step()),
            buffer_policy: match booking.buffer_policy() {
                BufferPolicy::WithinWorkingHours => WITHIN_WORKING_HOURS,
                BufferPolicy::MayExceedClosing => MAY_EXCEED_CLOSING,
            }
            .to_owned(),
            min_advance_minutes: minutes(booking.min_advance()),
            max_advance_minutes: minutes(booking.max_advance()),
            min_notice_minutes: minutes(customer.min_notice()),
            max_active_per_phone: customer.max_active_per_phone(),
            emails: EmailsDto::new(settings.emails),
        }
    }

    pub(super) fn into_change(self) -> Result<SettingsChange, ApiError> {
        let buffer_policy = match self.buffer_policy.as_str() {
            WITHIN_WORKING_HOURS => BufferPolicy::WithinWorkingHours,
            MAY_EXCEED_CLOSING => BufferPolicy::MayExceedClosing,
            _ => return Err(ApiError::INVALID_REQUEST),
        };
        let booking = BookingPolicy::new(
            duration(self.slot_step_minutes),
            duration(self.min_advance_minutes),
            duration(self.max_advance_minutes),
            buffer_policy,
        );
        let notice = duration(self.min_notice_minutes);
        let customer = CustomerPolicy::new(notice, self.max_active_per_phone);
        Ok(SettingsChange {
            name: DisplayName::new(&self.name).map_err(|_| ApiError::INVALID_DISPLAY_NAME)?,
            locale: Locale::new(&self.locale).map_err(|_| ApiError::INVALID_LOCALE)?,
            booking_policy: booking.map_err(|_| ApiError::INVALID_BOOKING_POLICY)?,
            customer_policy: customer.map_err(|_| ApiError::INVALID_CUSTOMER_POLICY)?,
            emails: self.emails.into_preferences()?,
        })
    }
}
