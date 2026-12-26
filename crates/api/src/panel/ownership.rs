//! Transferring the ownership of a business to another member.
//!
//! The owner offers it ([`Owning`]); any member may be the recipient, so the
//! rest only asks for a member ([`Acting`]). What each of them may do is
//! decided where it is written, and an offer between others looks like none.
//!
//! There is no `If-Match` here: the identifiers of the member and of the offer
//! already say what is agreed on.

mod dto;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use tempro_core::{
    AcceptOwnership, JobId, NewJob, OfferOwnership, OwnershipOffer, TransferId, handover_jobs,
    offer_jobs,
};

use self::dto::{OfferBody, TransferDto};
use super::access::{Acting, Owning};
use super::configuration::ChangedDto;
use super::team::no_business;
use super::{PanelApi, PanelStore};
use crate::business::extract::{Body, IdPath};
use crate::error::ApiError;
use crate::random;

pub(super) fn routes<S: PanelStore>() -> Router<PanelApi<S>> {
    let transfer = get(transfer::<S>).post(offer::<S>);
    let routes = Router::new()
        .route("/ownership-transfer", transfer)
        .route("/ownership-transfer/{id}", delete(close::<S>))
        .route("/ownership-transfer/{id}/accept", post(accept::<S>));
    Router::new().nest("/v1/panel/businesses/{slug}", routes)
}

impl<S: PanelStore> PanelApi<S> {
    /// Fresh identifiers for jobs.
    fn job_ids(&self) -> Result<[JobId; 2], ApiError> {
        Ok(random::ids(&*self.entropy)?.map(JobId::new))
    }

    /// The jobs that `make` returns, or none on a server that sends no emails.
    fn emails(
        &self,
        make: impl FnOnce() -> Result<Vec<NewJob>, ApiError>,
    ) -> Result<Vec<NewJob>, ApiError> {
        if self.emails { make() } else { Ok(Vec::new()) }
    }
}

fn transfer_id(IdPath(id): IdPath) -> Result<TransferId, ApiError> {
    id.map(TransferId::new).ok_or(ApiError::TRANSFER_NOT_FOUND)
}

async fn transfer<S: PanelStore>(
    State(api): State<PanelApi<S>>,
    Acting { membership, .. }: Acting,
) -> Result<Json<TransferDto>, ApiError> {
    let now = api.clock.now();
    let found = api
        .store
        .find_transfer(membership.tenant, membership.member, now);
    Ok(Json(TransferDto::new(found.await?.as_ref())))
}

async fn offer<S: PanelStore>(
    State(api): State<PanelApi<S>>,
    Owning(owner): Owning,
    Body(body): Body<OfferBody>,
) -> Result<(StatusCode, Json<TransferDto>), ApiError> {
    let (recipient, previous) = body.parse()?;
    let now = api.clock.now();
    let id = TransferId::new(api.new_id()?);
    let jobs = api.emails(|| {
        let jobs = offer_jobs(api.job_ids()?, id, now);
        jobs.map_err(|error| ApiError::internal(&error))
    })?;
    let request = OfferOwnership {
        tenant: owner.membership.tenant,
        offer: OwnershipOffer::new(id, owner.membership.member, recipient, previous, now),
        signed_in: owner.signed_in,
        now,
        jobs,
    };
    let made = api.store.offer_ownership(request).await;
    let made = made.map_err(no_business)?;
    tracing::info!("the ownership of a business was offered");
    Ok((StatusCode::CREATED, Json(TransferDto::new(Some(&made)))))
}

/// The owner cancels it, or the recipient declines it.
async fn close<S: PanelStore>(
    State(api): State<PanelApi<S>>,
    Acting { membership, .. }: Acting,
    id: IdPath,
) -> Result<Json<TransferDto>, ApiError> {
    let id = transfer_id(id)?;
    let now = api.clock.now();
    let actor = membership.member;
    let closed = api.store.close_transfer(membership.tenant, actor, id, now);
    closed.await.map_err(no_business)?;
    tracing::info!("an offer of the ownership of a business was closed");
    Ok(Json(TransferDto::new(None)))
}

async fn accept<S: PanelStore>(
    State(api): State<PanelApi<S>>,
    acting: Acting,
    id: IdPath,
) -> Result<Json<ChangedDto>, ApiError> {
    let transfer = transfer_id(id)?;
    let now = api.clock.now();
    let jobs = api.emails(|| {
        let ([new, previous], [forget, _]) = (api.job_ids()?, api.job_ids()?);
        let jobs = handover_jobs([new, previous, forget], transfer, now);
        jobs.map_err(|error| ApiError::internal(&error))
    })?;
    let request = AcceptOwnership {
        tenant: acting.membership.tenant,
        actor: acting.membership.member,
        transfer,
        signed_in: acting.signed_in,
        now,
        jobs,
    };
    let saved = api.store.accept_ownership(request).await;
    let saved = saved.map_err(no_business)?;
    tracing::info!("the ownership of a business changed hands");
    Ok(Json(ChangedDto::new(&saved)))
}
