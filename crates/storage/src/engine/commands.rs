//! The appointment commands: book, reschedule and cancel.

use jiff::Timestamp;
use jiff::civil::Date;
use tempro_core::{
    Appointment, AppointmentView, BookRequest, BookableDay, BookingId, BookingRecord,
    BusinessCalendar, CancelRequest, CommandOutcome, CustomerPolicy, EntryStatus, Operation,
    Rejection, RescheduleRequest, ServiceTiming, StaffConfig, StorageError,
};

use super::jobs::insert_jobs;
use super::{
    Engine, Gate, Step, appointment_of, conclude, corrupt, gate, loaded_from, remember, replayed,
    row_of, version_of, view_of,
};
use crate::business_session::{BookingRow, BusinessSession as _};
use crate::session::{Backend, Kind, Session as _, Write};

/// How often one candidate is retried after a deadlock victim rollback.
const CONTENDED_ATTEMPTS: u32 = 3;

/// The result of one try at one candidate.
enum Attempt {
    Booked(AppointmentView),
    Rejected(Rejection),
    /// The overlap guard fired.
    Overlap,
    /// A deadlock victim: re-validate and try again.
    Contended,
}

/// The date a booking at `start` is validated on and the window to load, in
/// epoch seconds.
fn window(
    calendar: &BusinessCalendar,
    start: Timestamp,
    service: &ServiceTiming,
) -> Result<(Date, i64, i64), StorageError> {
    let date = calendar.date_of(start);
    let window = calendar
        .agenda_window(date, date, service)
        .map_err(|e| StorageError::InvalidRequest(e.to_string()))?;
    Ok((date, window.start().as_second(), window.end().as_second()))
}

fn check_notice(
    policy: Option<CustomerPolicy>,
    now: Timestamp,
    appointment: &Appointment,
) -> Result<(), StorageError> {
    match policy {
        Some(policy) if !policy.allows_change(now, appointment.start()) => {
            Err(StorageError::NoticeTooShort)
        }
        _ => Ok(()),
    }
}

fn count_of(raw: i64) -> Result<u64, StorageError> {
    u64::try_from(raw).map_err(|_| corrupt("negative number of bookings"))
}

fn booking_row(id: BookingId, record: &BookingRecord) -> BookingRow {
    BookingRow {
        id: id.as_uuid(),
        service: record.service.id.as_uuid(),
        service_name: record.service.name.as_str().to_owned(),
        price_minor: i64::from(record.service.price.amount_minor),
        currency: record.service.price.currency.as_str().to_owned(),
        customer_name: record.customer.name.as_str().to_owned(),
        customer_phone: record.customer.phone.as_str().to_owned(),
        customer_email: record
            .customer
            .email
            .as_ref()
            .map(|e| e.as_str().to_owned()),
        source: record.source.as_str().to_owned(),
        manage_token_hash: record.manage_token.as_bytes().to_vec(),
    }
}

impl<B: Backend> Engine<B> {
    pub(crate) async fn book(&self, request: BookRequest) -> Result<CommandOutcome, StorageError> {
        if request.candidates.is_empty() {
            return Err(StorageError::InvalidRequest("no candidates".to_owned()));
        }
        let mut session = self.backend.begin(request.tenant.as_uuid(), true).await?;
        let result = Self::book_in(&mut session, &request).await;
        conclude(session, result).await
    }

    async fn book_in(
        session: &mut B::Session,
        request: &BookRequest,
    ) -> Result<Step<CommandOutcome>, StorageError> {
        let claim = match gate(
            session,
            Operation::Book,
            request.idempotency.as_ref(),
            request.now,
        )
        .await?
        {
            Gate::Replay(view) => return Ok(replayed(view)),
            Gate::Run(claim) => claim,
        };
        // Lock every candidate up front in ascending id order (a canonical
        // order keeps concurrent "any professional" bookings from forming
        // lock cycles) and check that the configuration the caller read is
        // still the current one: a configuration change takes the same lock.
        let mut locking: Vec<&StaffConfig> = request.candidates.iter().collect();
        locking.sort_by_key(|candidate| candidate.staff);
        for candidate in locking {
            let current = session
                .lock_staff(candidate.staff.as_uuid())
                .await?
                .map(version_of)
                .ok_or(StorageError::NotFound)?;
            if current != candidate.config_version {
                return Err(StorageError::StaleConfiguration {
                    expected: candidate.config_version,
                    current,
                });
            }
        }
        let (date, from, to) = window(&request.calendar, request.start, &request.service)?;
        let mut first_rejection = None;
        let mut taken = false;
        for candidate in &request.candidates {
            let mut attempt = Attempt::Contended;
            for _ in 0..CONTENDED_ATTEMPTS {
                attempt =
                    Self::try_candidate(session, request, candidate, (date, from, to)).await?;
                if !matches!(attempt, Attempt::Contended) {
                    break;
                }
            }
            match attempt {
                Attempt::Booked(view) => {
                    // Only now, so that a start nobody can take says nothing
                    // about the phone. An error rolls the appointment back.
                    Self::check_phone_limit(session, request).await?;
                    if let Some(record) = &request.record {
                        let row = booking_row(request.booking, record);
                        session.insert_booking(&row).await?;
                    }
                    insert_jobs(session, &request.jobs).await?;
                    remember(session, claim.as_ref(), &view).await?;
                    return Ok(Step::Commit(CommandOutcome {
                        appointment: view,
                        replayed: false,
                    }));
                }
                Attempt::Rejected(rejection) => {
                    taken |= rejection == Rejection::Taken;
                    first_rejection.get_or_insert(rejection);
                }
                // Still contended after the retries, or the guard fired.
                Attempt::Contended | Attempt::Overlap => taken = true,
            }
        }
        Err(StorageError::Rejected(if taken {
            Rejection::Taken
        } else {
            first_rejection.unwrap_or(Rejection::Taken)
        }))
    }

    /// Enforces the limit of future active bookings of the customer's phone.
    ///
    /// The staff locks do not serialize two bookings of one phone with
    /// different professionals, so the phone has its own lock, held until the
    /// end of the transaction. It is always taken after every staff lock and
    /// nothing is locked after it, so it cannot be part of a lock cycle.
    async fn check_phone_limit(
        session: &mut B::Session,
        request: &BookRequest,
    ) -> Result<(), StorageError> {
        let Some(record) = &request.record else {
            return Ok(());
        };
        let phone = record.customer.phone.as_str();
        session.lock_phone(phone).await?;
        let active = session
            .count_future_bookings(phone, request.now.as_second())
            .await?;
        if !record.policy.allows_another(count_of(active)?) {
            return Err(StorageError::PhoneLimitReached);
        }
        Ok(())
    }

    /// One try at one candidate: reload, re-validate, insert behind the
    /// guard inside a savepoint (rolled back when the guard or a deadlock
    /// fires, so the next candidate or retry can proceed).
    async fn try_candidate(
        session: &mut B::Session,
        request: &BookRequest,
        candidate: &StaffConfig,
        (date, from, to): (Date, i64, i64),
    ) -> Result<Attempt, StorageError> {
        let staff = candidate.staff.as_uuid();
        let loaded = loaded_from(&session.load_active(staff, from, to).await?, None)?;
        let day = BookableDay::new(
            &request.calendar,
            &loaded.agenda(&candidate.schedule, &candidate.days_off),
            date,
        )
        .map_err(|e| StorageError::InvalidRequest(e.to_string()))?;
        let appointment = match day.check_start(&request.service, request.now, request.start) {
            Ok(appointment) => appointment,
            Err(rejection) => return Ok(Attempt::Rejected(rejection)),
        };
        let view = AppointmentView {
            id: request.appointment,
            booking: request.booking,
            staff: candidate.staff,
            appointment,
            status: EntryStatus::Active,
        };
        session.savepoint().await?;
        match session.insert_entry(&row_of(&view)).await? {
            Write::Done => {
                session.release_savepoint().await?;
                Ok(Attempt::Booked(view))
            }
            Write::Overlap => {
                session.rollback_to_savepoint().await?;
                Ok(Attempt::Overlap)
            }
            Write::Contended => {
                session.rollback_to_savepoint().await?;
                Ok(Attempt::Contended)
            }
        }
    }

    pub(crate) async fn reschedule(
        &self,
        request: RescheduleRequest,
    ) -> Result<CommandOutcome, StorageError> {
        let mut session = self.backend.begin(request.tenant.as_uuid(), true).await?;
        let result = Self::reschedule_in(&mut session, &request).await;
        conclude(session, result).await
    }

    async fn reschedule_in(
        session: &mut B::Session,
        request: &RescheduleRequest,
    ) -> Result<Step<CommandOutcome>, StorageError> {
        let claim = match gate(
            session,
            Operation::Reschedule,
            request.idempotency.as_ref(),
            request.now,
        )
        .await?
        {
            Gate::Replay(view) => return Ok(replayed(view)),
            Gate::Run(claim) => claim,
        };
        let staff = request.staff.staff.as_uuid();
        let current = session
            .lock_staff(staff)
            .await?
            .map(version_of)
            .ok_or(StorageError::NotFound)?;
        if current != request.staff.config_version {
            return Err(StorageError::StaleConfiguration {
                expected: request.staff.config_version,
                current,
            });
        }
        let stored = session
            .find_entry(request.appointment.as_uuid(), true)
            .await?
            .filter(|row| row.kind == Kind::Appointment && row.staff == staff)
            .ok_or(StorageError::NotFound)?;
        if stored.status != EntryStatus::Active {
            return Err(StorageError::NotActive);
        }
        let old = appointment_of(&stored)?;
        check_notice(request.customer_policy, request.now, &old)?;
        let service = match request.service {
            Some(service) => service,
            // Keep the snapshot: only an explicit service change takes the
            // service's current timing.
            None => ServiceTiming::new(old.service_range().duration(), old.buffer_after())
                .map_err(|e| corrupt(e.to_string()))?,
        };
        let (date, from, to) = window(&request.calendar, request.start, &service)?;
        // The agenda without the appointment itself.
        let loaded = loaded_from(
            &session.load_active(staff, from, to).await?,
            Some(stored.id),
        )?;
        let day = BookableDay::new(
            &request.calendar,
            &loaded.agenda(&request.staff.schedule, &request.staff.days_off),
            date,
        )
        .map_err(|e| StorageError::InvalidRequest(e.to_string()))?;
        let moved = day.check_start(&service, request.now, request.start)?;
        let guard = session
            .move_entry(
                stored.id,
                staff,
                moved.start().as_second(),
                moved.service_range().end().as_second(),
                moved.blocked_range().end().as_second(),
            )
            .await?;
        // A deadlock victim is reported like a lost race: the other writer
        // holds an overlapping row. The whole transaction rolls back.
        if guard != Write::Done {
            return Err(StorageError::Rejected(Rejection::Taken));
        }
        let view = AppointmentView {
            appointment: moved,
            ..view_of(&stored)?
        };
        if moved.start() != old.start() {
            insert_jobs(session, &request.jobs).await?;
        }
        remember(session, claim.as_ref(), &view).await?;
        Ok(Step::Commit(CommandOutcome {
            appointment: view,
            replayed: false,
        }))
    }

    pub(crate) async fn cancel(
        &self,
        request: CancelRequest,
    ) -> Result<CommandOutcome, StorageError> {
        let mut session = self.backend.begin(request.tenant.as_uuid(), true).await?;
        let result = Self::cancel_in(&mut session, &request).await;
        conclude(session, result).await
    }

    async fn cancel_in(
        session: &mut B::Session,
        request: &CancelRequest,
    ) -> Result<Step<CommandOutcome>, StorageError> {
        let claim = match gate(
            session,
            Operation::Cancel,
            request.idempotency.as_ref(),
            request.now,
        )
        .await?
        {
            Gate::Replay(view) => return Ok(replayed(view)),
            Gate::Run(claim) => claim,
        };
        let id = request.appointment.as_uuid();
        // Locked before it is read, so the notice is checked against a start
        // that a concurrent reschedule cannot change.
        let mut row = session
            .find_entry(id, true)
            .await?
            .filter(|row| row.kind == Kind::Appointment)
            .ok_or(StorageError::NotFound)?;
        // Naturally idempotent: an already cancelled appointment succeeds
        // unchanged, whatever the notice.
        if row.status == EntryStatus::Active {
            check_notice(request.customer_policy, request.now, &appointment_of(&row)?)?;
            session.cancel_entry(id, Kind::Appointment).await?;
            row.status = EntryStatus::Cancelled;
            insert_jobs(session, &request.jobs).await?;
        }
        let view = view_of(&row)?;
        remember(session, claim.as_ref(), &view).await?;
        Ok(Step::Commit(CommandOutcome {
            appointment: view,
            replayed: false,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_negative_count_is_corrupt() {
        assert_eq!(count_of(2), Ok(2));
        assert!(matches!(count_of(-1), Err(StorageError::Corrupt(_))));
    }
}
