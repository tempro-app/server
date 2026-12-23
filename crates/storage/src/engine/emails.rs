//! Emails about a booking: decide and store the token in one transaction.

use jiff::Timestamp;
use tempro_core::{
    BookingEmail, EmailDecision, EmailPreferences, EmailRequest, EmailSkip, NEWS_LIMIT,
    NEWS_PERIOD, StorageError, reminder_job,
};

use super::business::{invalid, preferences_of};
use super::jobs::insert_jobs;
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
        // Read here and not before: whoever turns an email off stops those that
        // are waiting too.
        let preferences = match session.find_settings().await? {
            Some(settings) => preferences_of(&settings)?,
            None => EmailPreferences::default(),
        };
        let checked = request.email.check(&details, &preferences, request.now);
        let too_early = checked == Err(EmailSkip::TooEarly);
        if let Err(reason) = checked
            && !too_early
        {
            return skip(reason);
        }
        let start = details.appointment.appointment.start();
        if request.email == BookingEmail::Reminder {
            let reminded = session
                .job_that_reminded(booking, start.as_second())
                .await?;
            if reminded.is_some_and(|job| job != request.job.as_uuid()) {
                return skip(EmailSkip::AlreadyReminded);
            }
            // One that this job began goes on, however short the lead is now:
            // another job could not finish it.
            if too_early && reminded.is_none() {
                Self::remind_later(session, request, start, &preferences).await?;
                return Ok(Step::Commit(EmailDecision::Skip(EmailSkip::TooEarly)));
            }
        }
        if let Some(token) = request.token {
            let row = EmailTokenRow {
                token_hash: token.as_bytes().to_vec(),
                booking,
                job: request.job.as_uuid(),
                purpose: request.email.as_str(),
                start: start.as_second(),
                created: request.now.as_second(),
            };
            if request.email.is_limited()
                && let Some(address) = &details.customer.email
            {
                let since = row.created - NEWS_PERIOD.as_secs();
                let others = session
                    .count_news_of_other_jobs(row.job, address.as_str(), since)
                    .await?;
                if others >= i64::from(NEWS_LIMIT) {
                    return skip(EmailSkip::TooMany);
                }
            }
            session.insert_email_token(&row).await?;
        }
        Ok(Step::Commit(EmailDecision::Send(Box::new(details))))
    }
    /// The appointment moved or the lead changed since the job was stored:
    /// another job takes its place, at the right time.
    async fn remind_later(
        session: &mut B::Session,
        request: &EmailRequest,
        start: Timestamp,
        preferences: &EmailPreferences,
    ) -> Result<(), StorageError> {
        let Some(lead) = preferences.reminder else {
            return Ok(());
        };
        let job = reminder_job(request.next, request.booking, start, lead, request.now);
        let job = job.map_err(invalid("reminder job"))?;
        insert_jobs(session, job.as_slice()).await
    }
}
