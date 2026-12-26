//! The command flows, written once for every backend.
//!
//! Each command is one transaction: claim the idempotency key (if any), take
//! the staff lock, reload the agenda by interval intersection, re-validate
//! with [`tempro_core::BookableDay::check_start`], write behind the overlap guard, store
//! the response, commit. Any error drops the transaction, which releases the
//! idempotency claim with everything else.

mod blocks;
mod business;
mod commands;
mod configuration;
mod emails;
mod jobs;
mod ownership;
mod panel;
mod ports;
mod settings;
mod team;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use tempro_core::{
    Appointment, AppointmentId, AppointmentView, BookingId, CommandOutcome, EntryStatus,
    IDEMPOTENCY_TTL, IdempotencyRequest, LoadedAgenda, Operation, StaffId, StorageError, TenantId,
    TimeRange,
};
use uuid::Uuid;

pub(crate) use ownership::impl_ownership_port;
pub(crate) use panel::impl_panel_ports;
pub(crate) use ports::impl_ports;

use crate::session::{Backend, Claim, EntryRow, KeyClaim, Kind, Session, StoredKey, parse_status};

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
    let claim = claim_of(operation, request, now);
    match session.claim_key(&claim).await? {
        Claim::Claimed => Ok(Gate::Run(Some(claim))),
        Claim::Existing(stored) => Ok(Gate::Replay(replay_of(&claim, stored)?)),
    }
}

fn claim_of(operation: Operation, request: &IdempotencyRequest, now: Timestamp) -> KeyClaim {
    let expires_at = now.checked_add(IDEMPOTENCY_TTL).unwrap_or(Timestamp::MAX);
    KeyClaim {
        operation: operation.as_str(),
        caller: request.caller.scope(),
        key: request.key.as_uuid(),
        payload_hash: *request.payload_hash.as_bytes(),
        now: now.as_second(),
        expires_at: expires_at.as_second(),
    }
}

/// The response stored under a live key, if it is bound to the same payload.
fn replay_of(claim: &KeyClaim, stored: StoredKey) -> Result<AppointmentView, StorageError> {
    if stored.payload_hash != claim.payload_hash {
        return Err(StorageError::PayloadMismatch);
    }
    let json = stored
        .response
        .ok_or_else(|| corrupt("idempotency claim without response"))?;
    view_from_response(&json)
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

impl<B: Backend> Engine<B> {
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
        let result = Self::bump_config_version_in(&mut session, staff).await;
        conclude(session, result.map(Step::Commit)).await
    }
}
