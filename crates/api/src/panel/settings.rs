//! Changing the settings of a business: how it presents itself, how it takes
//! bookings, and which emails its customers get.
//!
//! They are read with the rest of the [configuration](super::configuration)
//! and share its version. Whether the member may make the change is decided
//! again where it is written, by the role they have then.

mod dto;

use axum::extract::State;
use axum::routing::put;
use axum::{Json, Router};

pub(super) use self::dto::SettingsDto;
use super::access::Managing;
use super::configuration::ChangedDto;
use super::team::no_business;
use super::{PanelApi, PanelStore};
use crate::business::extract::{BasedOn, Body};
use crate::error::ApiError;

pub(super) fn routes<S: PanelStore>() -> Router<PanelApi<S>> {
    let path = "/v1/panel/businesses/{slug}/settings";
    Router::new().route(path, put(replace_settings::<S>))
}

/// Works without a mail server too: the emails are chosen for when there is
/// one.
async fn replace_settings<S: PanelStore>(
    State(api): State<PanelApi<S>>,
    Managing(tenant, actor): Managing,
    BasedOn(version): BasedOn,
    Body(body): Body<SettingsDto>,
) -> Result<Json<ChangedDto>, ApiError> {
    let change = body.into_change()?;
    let changed = api.store.change_settings(tenant, actor, version, change);
    let changed = changed.await.map_err(no_business)?;
    tracing::info!("the settings of a business were changed");
    Ok(Json(ChangedDto::new(&changed)))
}
