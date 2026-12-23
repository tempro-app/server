//! Emails about a booking: decide and store the token in one transaction.

use tempro_core::{BookingEmail, EmailDecision, EmailRequest, EmailSkip, StorageError};

use super::{Engine, Step, conclude};
use crate::business_session::{BookingKey, BusinessSession as _};
use crate::email_session::{EmailSession as _, EmailTokenRow};
use crate::session::{Backend, Session as _};

impl<B: Backend> Engine<B> {
    pub(crate) async fn prepare_email(
        &self,
        request: &EmailRequest,
    ) -> Result<EmailDecision, StorageError> {
        let mut session = self.backend.begin(request.tenant.as_uuid(), true).await?;
        let result = Self::prepare_email_in(&mut session, request).await;
        conclude(session, result).await
    }

    async fn prepare_email_in(
        session: &mut B::Session,
        request: &EmailRequest,
    ) -> Result<Step<EmailDecision>, StorageError> {
        let skip = |reason| Ok(Step::Discard(EmailDecision::Skip(reason)));
        session.limit_lock_wait().await?;
        let booking = request.booking.as_uuid();
        let Some(entry) = session.find_booking_entry(booking).await? else {
            return skip(EmailSkip::NoBooking);
        };
        // The commands that change the appointment take the same lock, and so
        // does every other email about it. What was read before is stale.
        session.find_entry(entry.id, true).await?;
        let key = BookingKey::Id(booking);
        let Some(details) = Self::details_in(session, key).await? else {
            return skip(EmailSkip::NoBooking);
        };
        if let Err(reason) = request.email.check(&details, request.now) {
            return skip(reason);
        }
        if let Some(token) = request.token {
            let row = EmailTokenRow {
                token_hash: token.as_bytes().to_vec(),
                booking,
                job: request.job.as_uuid(),
                purpose: request.email.as_str(),
                start: details.appointment.appointment.start().as_second(),
            };
            if request.email == BookingEmail::Reminder
                && session.has_token_of_another_job(&row).await?
            {
                return skip(EmailSkip::AlreadyReminded);
            }
            session.insert_email_token(&row).await?;
        }
        Ok(Step::Commit(EmailDecision::Send(Box::new(details))))
    }
}
