//! Managing a business: its services, professionals, opening hours and days
//! off. Its [settings](super::settings) are read here too.
//!
//! Every change says which version of the configuration it is based on
//! ([`BasedOn`]) and is refused if somebody changed anything since. That also
//! makes a repeated request harmless.

mod dto;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use tempro_core::{
    ConfigurationChange, ConfigurationSaved, DayOffId, ServiceId, StaffId, StorageError, TenantId,
};
use uuid::Uuid;

pub(super) use self::dto::{ChangedDto, CreatedDto};
use self::dto::{
    ConfigurationDto, CreatedDayOffDto, DayOffBody, HoursBody, ServiceBody, StaffBody,
};
use super::access::Managing;
use super::{PanelApi, PanelStore};
use crate::business::extract::{BasedOn, Body, IdPath};
use crate::error::ApiError;
use crate::random;

pub(super) fn routes<S: PanelStore>() -> Router<PanelApi<S>> {
    let routes = Router::new()
        .route("/configuration", get(configuration::<S>))
        .route("/services", post(add_service::<S>))
        .route("/services/{id}", put(replace_service::<S>))
        .route("/staff", post(add_staff::<S>))
        .route("/staff/{id}", put(replace_staff::<S>))
        .route("/hours", put(replace_hours::<S>))
        .route("/days-off", post(add_day_off::<S>))
        .route("/days-off/{id}", delete(remove_day_off::<S>));
    Router::new().nest("/v1/panel/businesses/{slug}", routes)
}

impl<S: PanelStore> PanelApi<S> {
    /// Makes the change. `missing` answers for the id it names, if that is not
    /// of this business.
    async fn change(
        &self,
        tenant: TenantId,
        BasedOn(version): BasedOn,
        change: ConfigurationChange,
        missing: ApiError,
    ) -> Result<ConfigurationSaved, ApiError> {
        let changed = self.store.change_configuration(tenant, version, change);
        let changed = changed.await.map_err(|error| match error {
            StorageError::NotFound => missing,
            other => other.into(),
        })?;
        tracing::info!("the configuration of a business was changed");
        Ok(changed)
    }

    pub(super) fn new_id(&self) -> Result<Uuid, ApiError> {
        random::ids(&*self.entropy).map(|[id, _]| id)
    }
}

async fn configuration<S: PanelStore>(
    State(api): State<PanelApi<S>>,
    Managing(tenant, _): Managing,
) -> Result<Json<ConfigurationDto>, ApiError> {
    let configuration = api.store.load_configuration(tenant).await?;
    let configuration = configuration.ok_or(ApiError::BUSINESS_NOT_FOUND)?;
    let now = api.clock.now();
    Ok(Json(ConfigurationDto::new(&configuration, now, api.emails)))
}

type Created = (StatusCode, Json<CreatedDto>);

async fn add_service<S: PanelStore>(
    State(api): State<PanelApi<S>>,
    Managing(tenant, _): Managing,
    version: BasedOn,
    Body(body): Body<ServiceBody>,
) -> Result<Created, ApiError> {
    let id = api.new_id()?;
    let change = ConfigurationChange::AddService(body.into_service(ServiceId::new(id))?);
    let missing = ApiError::BUSINESS_NOT_FOUND;
    let changed = api.change(tenant, version, change, missing).await?;
    Ok((StatusCode::CREATED, Json(CreatedDto::new(id, &changed))))
}

async fn replace_service<S: PanelStore>(
    State(api): State<PanelApi<S>>,
    Managing(tenant, _): Managing,
    version: BasedOn,
    IdPath(id): IdPath,
    Body(body): Body<ServiceBody>,
) -> Result<Json<ChangedDto>, ApiError> {
    let id = ServiceId::new(id.ok_or(ApiError::SERVICE_NOT_FOUND)?);
    let change = ConfigurationChange::ReplaceService(body.into_service(id)?);
    let missing = ApiError::SERVICE_NOT_FOUND;
    let changed = api.change(tenant, version, change, missing).await?;
    Ok(Json(ChangedDto::new(&changed)))
}

async fn add_staff<S: PanelStore>(
    State(api): State<PanelApi<S>>,
    Managing(tenant, _): Managing,
    version: BasedOn,
    Body(body): Body<StaffBody>,
) -> Result<Created, ApiError> {
    let id = api.new_id()?;
    let change = ConfigurationChange::AddProfessional(body.into_professional(StaffId::new(id))?);
    let missing = ApiError::BUSINESS_NOT_FOUND;
    let changed = api.change(tenant, version, change, missing).await?;
    Ok((StatusCode::CREATED, Json(CreatedDto::new(id, &changed))))
}

async fn replace_staff<S: PanelStore>(
    State(api): State<PanelApi<S>>,
    Managing(tenant, _): Managing,
    version: BasedOn,
    IdPath(id): IdPath,
    Body(body): Body<StaffBody>,
) -> Result<Json<ChangedDto>, ApiError> {
    let id = StaffId::new(id.ok_or(ApiError::STAFF_NOT_FOUND)?);
    let change = ConfigurationChange::ReplaceProfessional(body.into_professional(id)?);
    let missing = ApiError::STAFF_NOT_FOUND;
    let changed = api.change(tenant, version, change, missing).await?;
    Ok(Json(ChangedDto::new(&changed)))
}

async fn replace_hours<S: PanelStore>(
    State(api): State<PanelApi<S>>,
    Managing(tenant, _): Managing,
    version: BasedOn,
    Body(body): Body<HoursBody>,
) -> Result<Json<ChangedDto>, ApiError> {
    let change = ConfigurationChange::ReplaceHours(body.into_schedule()?);
    let missing = ApiError::BUSINESS_NOT_FOUND;
    let changed = api.change(tenant, version, change, missing).await?;
    Ok(Json(ChangedDto::new(&changed)))
}

async fn add_day_off<S: PanelStore>(
    State(api): State<PanelApi<S>>,
    Managing(tenant, _): Managing,
    version: BasedOn,
    Body(body): Body<DayOffBody>,
) -> Result<(StatusCode, Json<CreatedDayOffDto>), ApiError> {
    let id = api.new_id()?;
    let change = ConfigurationChange::AddDayOff {
        day_off: body.into_day_off(DayOffId::new(id))?,
        now: api.clock.now(),
    };
    let missing = ApiError::STAFF_NOT_FOUND;
    let changed = api.change(tenant, version, change, missing).await?;
    let created = CreatedDayOffDto::new(id, &changed);
    Ok((StatusCode::CREATED, Json(created)))
}

async fn remove_day_off<S: PanelStore>(
    State(api): State<PanelApi<S>>,
    Managing(tenant, _): Managing,
    version: BasedOn,
    IdPath(id): IdPath,
) -> Result<Json<ChangedDto>, ApiError> {
    let id = DayOffId::new(id.ok_or(ApiError::DAY_OFF_NOT_FOUND)?);
    let change = ConfigurationChange::RemoveDayOff(id);
    let missing = ApiError::DAY_OFF_NOT_FOUND;
    let changed = api.change(tenant, version, change, missing).await?;
    Ok(Json(ChangedDto::new(&changed)))
}
