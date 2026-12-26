//! Transferring the ownership of a business.
//!
//! As a change to the members does, each write that makes, closes or accepts an
//! offer or hands the business over takes the configuration lock first and only
//! then reads who there is and what is on offer. So of two decisions about one
//! offer the second one sees what the first one did. Forgetting a transfer that
//! is done needs no turn: it only goes from unfinished notices to finished ones.

use jiff::Timestamp;
use tempro_core::{
    AcceptOwnership, ConfigurationSaved, DisplayName, ForgetTransfer, HandOverOwnership, Handover,
    Locale, NewJob, OfferOwnership, OpenTransfer, Ownership, OwnershipEmail, OwnershipError,
    OwnershipNotice, OwnershipNoticeRequest, OwnershipOffer, PreviousOwner, StorageError, Team,
    TenantId, TransferId, TransferParties, UserId, forget_job, forget_later,
};

use super::business::invalid;
use super::jobs::insert_jobs;
use super::panel::email_of;
use super::team::row_of;
use super::{Engine, Step, conclude, corrupt, instant, version_of};
use crate::business_session::BusinessSession as _;
use crate::configuration_session::ConfigurationSession as _;
use crate::email_session::EmailSession as _;
use crate::ownership_session::{DoneRow, OfferRow, OwnershipSession as _};
use crate::panel_session::PanelSession as _;
use crate::session::{Backend, Session as _};
use crate::team_session::TeamSession as _;

fn previous_owner_of(name: &str) -> Result<PreviousOwner, StorageError> {
    PreviousOwner::parse(name).ok_or_else(|| corrupt("unknown kind of transfer"))
}

fn offer_of(row: &OfferRow) -> Result<OwnershipOffer, StorageError> {
    Ok(OwnershipOffer {
        id: TransferId::new(row.id),
        owner: UserId::new(row.owner),
        recipient: UserId::new(row.recipient),
        previous_owner: previous_owner_of(&row.previous_owner)?,
        requested: instant(row.requested)?,
        expires: instant(row.expires)?,
    })
}

fn row_of_offer(offer: &OwnershipOffer) -> OfferRow {
    OfferRow {
        id: offer.id.as_uuid(),
        previous_owner: offer.previous_owner.as_str().to_owned(),
        owner: offer.owner.as_uuid(),
        recipient: offer.recipient.as_uuid(),
        requested: offer.requested.as_second(),
        expires: offer.expires.as_second(),
    }
}

/// What a write is decided on.
struct Current {
    team: Team,
    offer: Option<OwnershipOffer>,
}

impl Current {
    fn at(&self, now: Timestamp) -> Ownership<'_> {
        Ownership::new(&self.team, self.offer, now)
    }
}

impl<B: Backend> Engine<B> {
    /// `None` without settings.
    async fn current_in(session: &mut B::Session) -> Result<Option<Current>, StorageError> {
        let Some(team) = Self::team_in(session).await? else {
            return Ok(None);
        };
        let offer = session.offer().await?;
        let offer = offer.as_ref().map(offer_of).transpose()?;
        Ok(Some(Current { team, offer }))
    }

    /// Waits for the turn of a write, and reads.
    async fn turn_in(session: &mut B::Session) -> Result<Current, StorageError> {
        session.limit_lock_wait().await?;
        session.lock_config().await?;
        let current = Self::current_in(session).await?;
        current.ok_or(StorageError::NotFound)
    }

    pub(crate) async fn find_transfer(
        &self,
        tenant: TenantId,
        member: UserId,
        now: Timestamp,
    ) -> Result<Option<OpenTransfer>, StorageError> {
        let mut session = self.backend.begin_snapshot(tenant.as_uuid()).await?;
        let current = Self::current_in(&mut session).await;
        let _ = session.rollback().await;
        Ok(current?.and_then(|current| current.at(now).seen_by(member)))
    }

    pub(crate) async fn offer_ownership(
        &self,
        request: &OfferOwnership,
    ) -> Result<OpenTransfer, StorageError> {
        let mut session = self.backend.begin(request.tenant.as_uuid(), true).await?;
        let result = Self::offer_in(&mut session, request).await;
        conclude(session, result.map(Step::Commit)).await
    }

    async fn offer_in(
        session: &mut B::Session,
        request: &OfferOwnership,
    ) -> Result<OpenTransfer, StorageError> {
        let OfferOwnership { offer, now, .. } = request;
        let current = Self::turn_in(session).await?;
        let ownership = current.at(*now);
        ownership.check_offer(offer.owner, request.signed_in, offer.recipient)?;
        // One that is not open any more.
        session.delete_offer().await?;
        session.insert_offer(&row_of_offer(offer)).await?;
        insert_jobs(session, &request.jobs).await?;
        let made = Ownership::new(&current.team, Some(*offer), *now).open();
        made.ok_or_else(|| StorageError::InvalidRequest("the offer is over already".to_owned()))
    }

    pub(crate) async fn close_transfer(
        &self,
        tenant: TenantId,
        actor: UserId,
        transfer: TransferId,
        now: Timestamp,
    ) -> Result<(), StorageError> {
        let mut session = self.backend.begin(tenant.as_uuid(), true).await?;
        let result = Self::close_in(&mut session, actor, transfer, now).await;
        conclude(session, result.map(Step::Commit)).await
    }

    async fn close_in(
        session: &mut B::Session,
        actor: UserId,
        transfer: TransferId,
        now: Timestamp,
    ) -> Result<(), StorageError> {
        let current = Self::turn_in(session).await?;
        current.at(now).check_close(actor, transfer)?;
        session.delete_offer().await
    }

    pub(crate) async fn accept_ownership(
        &self,
        request: &AcceptOwnership,
    ) -> Result<ConfigurationSaved, StorageError> {
        let AcceptOwnership {
            tenant,
            transfer,
            now,
            ..
        } = *request;
        self.change_owner(tenant, transfer, now, &request.jobs, |ownership| {
            ownership.accept(request.actor, request.signed_in, transfer)
        })
        .await
    }

    pub(crate) async fn hand_over_ownership(
        &self,
        request: &HandOverOwnership,
    ) -> Result<(), StorageError> {
        let HandOverOwnership {
            tenant,
            transfer,
            now,
            ..
        } = *request;
        self.change_owner(tenant, transfer, now, &request.jobs, |ownership| {
            ownership.hand_over(request.member, &request.email, request.previous_owner)
        })
        .await
        .map(drop)
    }

    async fn change_owner(
        &self,
        tenant: TenantId,
        transfer: TransferId,
        now: Timestamp,
        jobs: &[NewJob],
        decide: impl FnOnce(Ownership<'_>) -> Result<Handover, OwnershipError> + Send,
    ) -> Result<ConfigurationSaved, StorageError> {
        let mut session = self.backend.begin(tenant.as_uuid(), true).await?;
        let result = async {
            let current = Self::turn_in(&mut session).await?;
            let handover = decide(current.at(now))?;
            Self::hand_over_in(&mut session, tenant, &handover).await?;
            if !jobs.is_empty() {
                let done = done_row(&handover.parties(), now);
                let id = transfer.as_uuid();
                session.insert_done_transfer(id, &done).await?;
                insert_jobs(&mut session, jobs).await?;
            }
            let version = session.bump_configuration().await?;
            Ok(ConfigurationSaved {
                version: version.map(version_of).ok_or(StorageError::NotFound)?,
                affected_appointments: 0,
            })
        }
        .await;
        conclude(session, result.map(Step::Commit)).await
    }

    /// Whatever was on offer is over. There is never more than one owner, not
    /// even between two statements: the index would refuse it.
    async fn hand_over_in(
        session: &mut B::Session,
        tenant: TenantId,
        handover: &Handover,
    ) -> Result<(), StorageError> {
        session.delete_offer().await?;
        if let Some(stays) = handover.previous_stays_as() {
            let row = row_of(tenant, &stays);
            session.update_member(row.id, &row.role, row.staff).await?;
        } else {
            let previous = handover.previous.id.as_uuid();
            session.delete_member(previous).await?;
        }
        let row = row_of(tenant, &handover.next);
        if !handover.joins {
            return session.update_member(row.id, &row.role, row.staff).await;
        }
        if session.insert_member(&row).await? {
            Ok(())
        } else {
            let new = "what is added must be new".to_owned();
            Err(StorageError::InvalidRequest(new))
        }
    }

    pub(crate) async fn ownership_notice(
        &self,
        request: OwnershipNoticeRequest,
    ) -> Result<Option<OwnershipNotice>, StorageError> {
        let tenant = request.tenant.as_uuid();
        let mut session = self.backend.begin_snapshot(tenant).await?;
        let notice = Self::notice_in(&mut session, request).await;
        let _ = session.rollback().await;
        notice
    }

    async fn notice_in(
        session: &mut B::Session,
        request: OwnershipNoticeRequest,
    ) -> Result<Option<OwnershipNotice>, StorageError> {
        let parties = if request.email.is_about_an_offer() {
            let current = Self::current_in(session).await?;
            current.and_then(|current| current.at(request.now).parties(request.transfer))
        } else {
            let done = session.done_transfer(request.transfer.as_uuid()).await?;
            done.as_ref().map(parties_of).transpose()?
        };
        let (Some(parties), Some(settings)) = (parties, session.find_settings().await?) else {
            return Ok(None);
        };
        Ok(Some(OwnershipNotice {
            parties,
            business: DisplayName::new(&settings.name).map_err(|e| corrupt(e.to_string()))?,
            locale: Locale::new(&settings.locale).map_err(|e| corrupt(e.to_string()))?,
        }))
    }

    pub(crate) async fn forget_transfer(
        &self,
        request: ForgetTransfer,
    ) -> Result<Option<Timestamp>, StorageError> {
        let mut session = self.backend.begin(request.tenant.as_uuid(), true).await?;
        let result = Self::forget_in(&mut session, request).await;
        conclude(session, result.map(Step::Commit)).await
    }

    /// The job that takes the place of this one has all its attempts, however
    /// often it is too early. A repetition leaves one more, which ends as the
    /// others do.
    async fn forget_in(
        session: &mut B::Session,
        request: ForgetTransfer,
    ) -> Result<Option<Timestamp>, StorageError> {
        session.limit_lock_wait().await?;
        let id = request.transfer.as_uuid();
        let Some(done) = session.done_transfer(id).await? else {
            return Ok(None);
        };
        let job = |run_at| {
            let job = forget_job(request.next, request.transfer, run_at);
            job.map_err(invalid("job that forgets a transfer"))
        };
        let kinds = [OwnershipEmail::NewOwner, OwnershipEmail::PreviousOwner];
        let kinds = kinds.map(OwnershipEmail::job_kind);
        // All the jobs of a transfer have the same payload.
        let payload = job(request.now)?.payload;
        let unfinished = session
            .has_unfinished([kinds[0].as_str(), kinds[1].as_str()], payload.as_json())
            .await?;
        let later = forget_later(instant(done.completed)?, unfinished, request.now);
        match later {
            Some(run_at) => insert_jobs(session, &[job(run_at)?]).await?,
            None => session.delete_done_transfer(id).await?,
        }
        Ok(later)
    }
}

fn done_row(parties: &TransferParties, now: Timestamp) -> DoneRow {
    DoneRow {
        previous_owner: parties.previous_owner.as_str().to_owned(),
        previous_email: parties.owner.as_str().to_owned(),
        new_email: parties.recipient.as_str().to_owned(),
        completed: now.as_second(),
    }
}

fn parties_of(row: &DoneRow) -> Result<TransferParties, StorageError> {
    Ok(TransferParties {
        owner: email_of(&row.previous_email)?,
        recipient: email_of(&row.new_email)?,
        previous_owner: previous_owner_of(&row.previous_owner)?,
    })
}

/// Implements the port for a store type with an `engine` field.
macro_rules! impl_ownership_port {
    ($store:ty) => {
        impl tempro_core::OwnershipStore for $store {
            async fn find_transfer(
                &self,
                tenant: tempro_core::TenantId,
                member: tempro_core::UserId,
                now: jiff::Timestamp,
            ) -> Result<Option<tempro_core::OpenTransfer>, tempro_core::StorageError> {
                self.engine.find_transfer(tenant, member, now).await
            }

            async fn offer_ownership(
                &self,
                request: tempro_core::OfferOwnership,
            ) -> Result<tempro_core::OpenTransfer, tempro_core::StorageError> {
                self.engine.offer_ownership(&request).await
            }

            async fn close_transfer(
                &self,
                tenant: tempro_core::TenantId,
                actor: tempro_core::UserId,
                transfer: tempro_core::TransferId,
                now: jiff::Timestamp,
            ) -> Result<(), tempro_core::StorageError> {
                let closed = self.engine.close_transfer(tenant, actor, transfer, now);
                closed.await
            }

            async fn accept_ownership(
                &self,
                request: tempro_core::AcceptOwnership,
            ) -> Result<tempro_core::ConfigurationSaved, tempro_core::StorageError> {
                self.engine.accept_ownership(&request).await
            }

            async fn hand_over_ownership(
                &self,
                request: tempro_core::HandOverOwnership,
            ) -> Result<(), tempro_core::StorageError> {
                self.engine.hand_over_ownership(&request).await
            }

            async fn ownership_notice(
                &self,
                request: tempro_core::OwnershipNoticeRequest,
            ) -> Result<Option<tempro_core::OwnershipNotice>, tempro_core::StorageError> {
                self.engine.ownership_notice(request).await
            }

            async fn forget_transfer(
                &self,
                request: tempro_core::ForgetTransfer,
            ) -> Result<Option<jiff::Timestamp>, tempro_core::StorageError> {
                self.engine.forget_transfer(request).await
            }
        }
    };
}

pub(crate) use impl_ownership_port;
