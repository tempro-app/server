//! The command flows, written once for every backend.
//!
//! Each command is one transaction: claim the idempotency key (if any), take
//! the staff lock, reload the agenda by interval intersection, re-validate
//! with [`BookableDay::check_start`], write behind the overlap guard, store
//! the response, commit. Any error drops the transaction, which releases the
//! idempotency claim with everything else.

use jiff::civil::Date;
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use tempro_core::{
    Appointment, AppointmentId, AppointmentView, BlockId, BlockOutcome, BlockRequest, BookRequest,
    BookableDay, BookingId, BusinessCalendar, CancelRequest, CommandOutcome,
    ConflictingAppointment, EntryStatus, IDEMPOTENCY_TTL, IdempotencyRequest, LoadedAgenda,
    Operation, Rejection, RescheduleRequest, ServiceTiming, StaffConfig, StaffId, StorageError,
    TenantId, TimeRange,
};
use uuid::Uuid;

use crate::session::{Backend, Claim, EntryRow, KeyClaim, Kind, Session, Write, parse_status};

/// How many times the block merge is attempted before giving up.
pub(crate) const DEFAULT_BLOCK_ATTEMPTS: u32 = 5;

/// The flows over one backend.
#[derive(Debug, Clone)]
pub(crate) struct Engine<B> {
    pub(crate) backend: B,
    pub(crate) block_attempts: u32,
}

/// What to do with the transaction after a flow succeeded.
enum Step<T> {
    Commit(T),
    /// Nothing changed (an idempotent replay): roll back.
    Discard(T),
}

/// The idempotency gate in front of a command.
enum Gate {
    Run(Option<KeyClaim>),
    Replay(AppointmentView),
}

/// The response stored with an idempotency key: identifiers and times only.
#[derive(Debug, Serialize, Deserialize)]
struct StoredResponse {
    appointment_id: Uuid,
    booking_id: Uuid,
    staff_id: Uuid,
    start: i64,
    service_end: i64,
    blocked_until: i64,
    status: String,
}

fn corrupt(message: impl Into<String>) -> StorageError {
    StorageError::Corrupt(message.into())
}

fn instant(seconds: i64) -> Result<Timestamp, StorageError> {
    Timestamp::from_second(seconds).map_err(|e| corrupt(e.to_string()))
}

fn appointment_of(row: &EntryRow) -> Result<Appointment, StorageError> {
    let service_end = row
        .service_end
        .ok_or_else(|| corrupt("appointment without service_end"))?;
    let service = TimeRange::new(instant(row.start)?, instant(service_end)?)
        .map_err(|e| corrupt(e.to_string()))?;
    Appointment::new(service, instant(row.blocked_until)?).map_err(|e| corrupt(e.to_string()))
}

fn view_of(row: &EntryRow) -> Result<AppointmentView, StorageError> {
    Ok(AppointmentView {
        id: AppointmentId::new(row.id),
        booking: BookingId::new(
            row.booking
                .ok_or_else(|| corrupt("appointment without booking_id"))?,
        ),
        staff: StaffId::new(row.staff),
        appointment: appointment_of(row)?,
        status: row.status,
    })
}

fn row_of(view: &AppointmentView) -> EntryRow {
    EntryRow {
        id: view.id.as_uuid(),
        staff: view.staff.as_uuid(),
        kind: Kind::Appointment,
        booking: Some(view.booking.as_uuid()),
        start: view.appointment.start().as_second(),
        service_end: Some(view.appointment.service_range().end().as_second()),
        blocked_until: view.appointment.blocked_range().end().as_second(),
        status: EntryStatus::Active,
    }
}

fn response_of(view: &AppointmentView) -> Result<String, StorageError> {
    let row = row_of(view);
    serde_json::to_string(&StoredResponse {
        appointment_id: row.id,
        booking_id: view.booking.as_uuid(),
        staff_id: row.staff,
        start: row.start,
        service_end: view.appointment.service_range().end().as_second(),
        blocked_until: row.blocked_until,
        status: view.status.as_str().to_owned(),
    })
    .map_err(|e| corrupt(e.to_string()))
}

fn view_from_response(json: &str) -> Result<AppointmentView, StorageError> {
    let stored: StoredResponse = serde_json::from_str(json).map_err(|e| corrupt(e.to_string()))?;
    view_of(&EntryRow {
        id: stored.appointment_id,
        staff: stored.staff_id,
        kind: Kind::Appointment,
        booking: Some(stored.booking_id),
        start: stored.start,
        service_end: Some(stored.service_end),
        blocked_until: stored.blocked_until,
        status: parse_status(&stored.status)?,
    })
}

/// The active appointments and blocks of `rows`, without the entry `except`.
fn loaded_from(rows: &[EntryRow], except: Option<Uuid>) -> Result<LoadedAgenda, StorageError> {
    let mut loaded = LoadedAgenda::default();
    for row in rows.iter().filter(|r| Some(r.id) != except) {
        match row.kind {
            Kind::Appointment => loaded.appointments.push(appointment_of(row)?),
            Kind::Block => loaded.blocks.push(
                TimeRange::new(instant(row.start)?, instant(row.blocked_until)?)
                    .map_err(|e| corrupt(e.to_string()))?,
            ),
        }
    }
    Ok(loaded)
}

/// The date a booking at `start` is validated on and the window to load, in
/// epoch seconds: the whole calendar day of the business plus the longest
/// reach of the service past its end. Loaded by interval intersection, this
/// is a superset of what [`BookableDay`] documents as required.
fn window(
    calendar: &BusinessCalendar,
    start: Timestamp,
    service: &ServiceTiming,
) -> Result<(Date, i64, i64), StorageError> {
    let invalid = |e: jiff::Error| StorageError::InvalidRequest(e.to_string());
    let date = calendar.date_of(start);
    let zone = &calendar.time_zone;
    let day_start = date
        .to_zoned_datetime(zone.clone())
        .map_err(invalid)?
        .timestamp();
    let day_end = date
        .tomorrow()
        .ok()
        .and_then(|next| next.to_zoned_datetime(zone.clone()).ok())
        .map_or(Timestamp::MAX, |z| z.timestamp());
    let reach = service
        .duration()
        .checked_add(service.buffer_after())
        .unwrap_or(SignedDuration::MAX);
    let end = day_end.checked_add(reach).unwrap_or(Timestamp::MAX);
    Ok((date, day_start.as_second(), end.as_second()))
}

/// Claims the idempotency key, or returns the stored response.
async fn gate<S: Session>(
    session: &mut S,
    operation: Operation,
    idempotency: Option<&IdempotencyRequest>,
    now: Timestamp,
) -> Result<Gate, StorageError> {
    let Some(request) = idempotency else {
        return Ok(Gate::Run(None));
    };
    let expires_at = now.checked_add(IDEMPOTENCY_TTL).unwrap_or(Timestamp::MAX);
    let claim = KeyClaim {
        operation: operation.as_str(),
        caller: request.caller.scope(),
        key: request.key.as_uuid(),
        payload_hash: *request.payload_hash.as_bytes(),
        now: now.as_second(),
        expires_at: expires_at.as_second(),
    };
    match session.claim_key(&claim).await? {
        Claim::Claimed => Ok(Gate::Run(Some(claim))),
        Claim::Existing {
            payload_hash,
            response,
        } => {
            if payload_hash != claim.payload_hash {
                return Err(StorageError::PayloadMismatch);
            }
            let json = response.ok_or_else(|| corrupt("idempotency claim without response"))?;
            Ok(Gate::Replay(view_from_response(&json)?))
        }
    }
}

/// Stores the response under the claim, if the command has one.
async fn remember<S: Session>(
    session: &mut S,
    claim: Option<&KeyClaim>,
    view: &AppointmentView,
) -> Result<(), StorageError> {
    if let Some(claim) = claim {
        session
            .complete_key(claim, view.id.as_uuid(), &response_of(view)?)
            .await?;
    }
    Ok(())
}

/// Commits, or rolls back, according to the flow result.
async fn conclude<S: Session, T>(
    session: S,
    result: Result<Step<T>, StorageError>,
) -> Result<T, StorageError> {
    match result {
        Ok(Step::Commit(value)) => {
            session.commit().await?;
            Ok(value)
        }
        Ok(Step::Discard(value)) => {
            session.rollback().await?;
            Ok(value)
        }
        Err(error) => {
            // The original error matters more than a failed rollback.
            let _ = session.rollback().await;
            Err(error)
        }
    }
}

fn replayed(view: AppointmentView) -> Step<CommandOutcome> {
    Step::Discard(CommandOutcome {
        appointment: view,
        replayed: true,
    })
}

fn version_of(raw: i64) -> u64 {
    u64::try_from(raw).unwrap_or_default()
}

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

/// Why one block merge attempt did not finish.
enum BlockAttempt {
    /// A concurrent writer won the race; try again.
    Retry,
    Fail(StorageError),
}

impl From<StorageError> for BlockAttempt {
    fn from(error: StorageError) -> Self {
        Self::Fail(error)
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
        let day = BookableDay::new(&request.calendar, &loaded.agenda(&candidate.schedule), date)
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
            &loaded.agenda(&request.staff.schedule),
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
        // Naturally idempotent: the update is guarded by `status = 'active'`
        // and an already cancelled appointment simply changes nothing.
        session.cancel_entry(id, Kind::Appointment).await?;
        let row = session
            .find_entry(id, false)
            .await?
            .filter(|row| row.kind == Kind::Appointment)
            .ok_or(StorageError::NotFound)?;
        let view = view_of(&row)?;
        remember(session, claim.as_ref(), &view).await?;
        Ok(Step::Commit(CommandOutcome {
            appointment: view,
            replayed: false,
        }))
    }

    pub(crate) async fn create_block(
        &self,
        request: BlockRequest,
    ) -> Result<BlockOutcome, StorageError> {
        for _ in 0..self.block_attempts {
            let mut session = self.backend.begin(request.tenant.as_uuid(), true).await?;
            match Self::block_in(&mut session, &request).await {
                Ok(outcome) => {
                    session.commit().await?;
                    return Ok(outcome);
                }
                Err(failure) => {
                    let _ = session.rollback().await;
                    match failure {
                        BlockAttempt::Retry => {}
                        BlockAttempt::Fail(error) => return Err(error),
                    }
                }
            }
        }
        Err(StorageError::Contention {
            attempts: self.block_attempts,
        })
    }

    async fn block_in(
        session: &mut B::Session,
        request: &BlockRequest,
    ) -> Result<BlockOutcome, BlockAttempt> {
        let staff = request.staff.as_uuid();
        // Serialize the read-then-write of the merge per professional.
        session
            .lock_staff(staff)
            .await?
            .ok_or(StorageError::NotFound)?;
        let rows = session
            .load_active(
                staff,
                request.range.start().as_second(),
                request.range.end().as_second(),
            )
            .await?;
        let conflicts = rows
            .iter()
            .filter(|row| row.kind == Kind::Appointment)
            .map(|row| {
                Ok(ConflictingAppointment {
                    id: AppointmentId::new(row.id),
                    appointment: appointment_of(row)?,
                })
            })
            .collect::<Result<Vec<_>, StorageError>>()?;
        if !conflicts.is_empty() {
            return Err(StorageError::BlockConflict(conflicts).into());
        }
        let mut merged = Vec::new();
        let (mut start, mut end) = (
            request.range.start().as_second(),
            request.range.end().as_second(),
        );
        for row in rows.iter().filter(|row| row.kind == Kind::Block) {
            session.cancel_entry(row.id, Kind::Block).await?;
            merged.push(BlockId::new(row.id));
            start = start.min(row.start);
            end = end.max(row.blocked_until);
        }
        let entry = EntryRow {
            id: request.block.as_uuid(),
            staff,
            kind: Kind::Block,
            booking: None,
            start,
            service_end: None,
            blocked_until: end,
            status: EntryStatus::Active,
        };
        match session.insert_entry(&entry).await? {
            Write::Overlap | Write::Contended => Err(BlockAttempt::Retry),
            Write::Done => Ok(BlockOutcome {
                block: request.block,
                range: TimeRange::new(instant(start)?, instant(end)?)
                    .map_err(|e| corrupt(e.to_string()))?,
                merged,
            }),
        }
    }

    pub(crate) async fn load_agenda(
        &self,
        tenant: TenantId,
        staff: StaffId,
        window: TimeRange,
    ) -> Result<LoadedAgenda, StorageError> {
        let mut session = self.backend.begin(tenant.as_uuid(), false).await?;
        let rows = session
            .load_active(
                staff.as_uuid(),
                window.start().as_second(),
                window.end().as_second(),
            )
            .await;
        // Read only: nothing to commit.
        let _ = session.rollback().await;
        loaded_from(&rows?, None)
    }

    pub(crate) async fn create_tenant(&self, tenant: TenantId) -> Result<(), StorageError> {
        let mut session = self.backend.begin(tenant.as_uuid(), true).await?;
        let result = session.create_tenant().await.map(Step::Commit);
        conclude(session, result).await
    }

    pub(crate) async fn create_staff(
        &self,
        tenant: TenantId,
        staff: StaffId,
    ) -> Result<(), StorageError> {
        let mut session = self.backend.begin(tenant.as_uuid(), true).await?;
        let result = session
            .create_staff(staff.as_uuid())
            .await
            .map(Step::Commit);
        conclude(session, result).await
    }

    pub(crate) async fn config_version(
        &self,
        tenant: TenantId,
        staff: StaffId,
    ) -> Result<u64, StorageError> {
        let mut session = self.backend.begin(tenant.as_uuid(), false).await?;
        let version = session.lock_staff(staff.as_uuid()).await;
        let _ = session.rollback().await;
        version?.map(version_of).ok_or(StorageError::NotFound)
    }

    pub(crate) async fn bump_config_version(
        &self,
        tenant: TenantId,
        staff: StaffId,
    ) -> Result<u64, StorageError> {
        let mut session = self.backend.begin(tenant.as_uuid(), true).await?;
        let result = session
            .bump_config(staff.as_uuid())
            .await
            .and_then(|v| v.map(version_of).ok_or(StorageError::NotFound))
            .map(Step::Commit);
        conclude(session, result).await
    }
}

/// Implements the core ports for a store type with an `engine` field.
macro_rules! impl_ports {
    ($store:ty) => {
        impl tempro_core::BookingStore for $store {
            async fn book(
                &self,
                request: tempro_core::BookRequest,
            ) -> Result<tempro_core::CommandOutcome, tempro_core::StorageError> {
                self.engine.book(request).await
            }

            async fn reschedule(
                &self,
                request: tempro_core::RescheduleRequest,
            ) -> Result<tempro_core::CommandOutcome, tempro_core::StorageError> {
                self.engine.reschedule(request).await
            }

            async fn cancel(
                &self,
                request: tempro_core::CancelRequest,
            ) -> Result<tempro_core::CommandOutcome, tempro_core::StorageError> {
                self.engine.cancel(request).await
            }
        }

        impl tempro_core::BlockStore for $store {
            async fn create_block(
                &self,
                request: tempro_core::BlockRequest,
            ) -> Result<tempro_core::BlockOutcome, tempro_core::StorageError> {
                self.engine.create_block(request).await
            }
        }

        impl tempro_core::AgendaReader for $store {
            async fn load_agenda(
                &self,
                tenant: tempro_core::TenantId,
                staff: tempro_core::StaffId,
                window: tempro_core::TimeRange,
            ) -> Result<tempro_core::LoadedAgenda, tempro_core::StorageError> {
                self.engine.load_agenda(tenant, staff, window).await
            }
        }

        impl tempro_core::StaffRegistry for $store {
            async fn create_tenant(
                &self,
                tenant: tempro_core::TenantId,
            ) -> Result<(), tempro_core::StorageError> {
                self.engine.create_tenant(tenant).await
            }

            async fn create_staff(
                &self,
                tenant: tempro_core::TenantId,
                staff: tempro_core::StaffId,
            ) -> Result<(), tempro_core::StorageError> {
                self.engine.create_staff(tenant, staff).await
            }

            async fn config_version(
                &self,
                tenant: tempro_core::TenantId,
                staff: tempro_core::StaffId,
            ) -> Result<u64, tempro_core::StorageError> {
                self.engine.config_version(tenant, staff).await
            }

            async fn bump_config_version(
                &self,
                tenant: tempro_core::TenantId,
                staff: tempro_core::StaffId,
            ) -> Result<u64, tempro_core::StorageError> {
                self.engine.bump_config_version(tenant, staff).await
            }
        }
    };
}

pub(crate) use impl_ports;
