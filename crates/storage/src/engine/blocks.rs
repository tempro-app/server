//! Creating blocks: the serialized merge with overlapping blocks.

use tempro_core::{
    AppointmentId, BlockId, BlockOutcome, BlockRequest, ConflictingAppointment, EntryStatus,
    StorageError, TimeRange,
};

use super::{Engine, appointment_of, corrupt, instant};
use crate::session::{Backend, EntryRow, Kind, Session as _, Write};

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
}
