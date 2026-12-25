//! Managing the members of a business: who signs in to its panel, and what
//! they may do there.
//!
//! The members share the version of the configuration, so a change is based on
//! one ([`BasedOn`]) like any other. [`Managing`] lets in whoever manages the
//! business; whether they may make this very change is decided where it is
//! written, by the role they have then.

mod dto;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, put};
use axum::{Json, Router};
use tempro_core::{ConfigurationSaved, StorageError, TeamChange, TenantId, UserId};

use self::dto::{MemberBody, NewMemberBody, TeamDto};
use super::access::Managing;
use super::configuration::{ChangedDto, CreatedDto};
use super::{PanelApi, PanelStore};
use crate::business::extract::{BasedOn, Body, IdPath};
use crate::error::ApiError;

pub(super) fn routes<S: PanelStore>() -> Router<PanelApi<S>> {
    let member = put(replace_member::<S>).delete(remove_member::<S>);
    let routes = Router::new()
        .route("/members", get(members::<S>).post(add_member::<S>))
        .route("/members/{id}", member);
    Router::new().nest("/v1/panel/businesses/{slug}", routes)
}

impl<S: PanelStore> PanelApi<S> {
    async fn change_team(
        &self,
        Managing(tenant, actor): Managing,
        BasedOn(version): BasedOn,
        change: TeamChange,
    ) -> Result<ConfigurationSaved, ApiError> {
        let changed = self.store.change_team(tenant, actor, version, change);
        let changed = changed.await.map_err(no_business)?;
        tracing::info!("the members of a business were changed");
        Ok(changed)
    }

    async fn team(&self, tenant: TenantId) -> Result<TeamDto, ApiError> {
        let team = self.store.load_team(tenant).await?;
        team.map(|team| TeamDto::new(&team))
            .ok_or(ApiError::BUSINESS_NOT_FOUND)
    }
}

/// Only the business itself can be missing: what else a change names has its
/// own errors.
pub(super) fn no_business(error: StorageError) -> ApiError {
    match error {
        StorageError::NotFound => ApiError::BUSINESS_NOT_FOUND,
        other => other.into(),
    }
}

async fn members<S: PanelStore>(
    State(api): State<PanelApi<S>>,
    Managing(tenant, _): Managing,
) -> Result<Json<TeamDto>, ApiError> {
    api.team(tenant).await.map(Json)
}

async fn add_member<S: PanelStore>(
    State(api): State<PanelApi<S>>,
    managing: Managing,
    version: BasedOn,
    Body(body): Body<NewMemberBody>,
) -> Result<(StatusCode, Json<CreatedDto>), ApiError> {
    let id = api.new_id()?;
    let change = TeamChange::Add(body.into_member(UserId::new(id))?);
    let changed = api.change_team(managing, version, change).await?;
    Ok((StatusCode::CREATED, Json(CreatedDto::new(id, &changed))))
}

async fn replace_member<S: PanelStore>(
    State(api): State<PanelApi<S>>,
    managing: Managing,
    version: BasedOn,
    IdPath(id): IdPath,
    Body(body): Body<MemberBody>,
) -> Result<Json<ChangedDto>, ApiError> {
    let id = UserId::new(id.ok_or(ApiError::MEMBER_NOT_FOUND)?);
    let change = body.into_change(id)?;
    let changed = api.change_team(managing, version, change).await?;
    Ok(Json(ChangedDto::new(&changed)))
}

async fn remove_member<S: PanelStore>(
    State(api): State<PanelApi<S>>,
    managing: Managing,
    version: BasedOn,
    IdPath(id): IdPath,
) -> Result<Json<ChangedDto>, ApiError> {
    let id = UserId::new(id.ok_or(ApiError::MEMBER_NOT_FOUND)?);
    let change = TeamChange::Remove(id);
    let changed = api.change_team(managing, version, change).await?;
    Ok(Json(ChangedDto::new(&changed)))
}
