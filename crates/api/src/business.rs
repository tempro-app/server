//! The public booking API: a customer without an account sees a business and
//! its openings, books, and manages the booking with a secret token.
//!
//! Handlers only translate HTTP; the use cases are in [`flow`].

pub(crate) mod dto;
mod emails;
pub(crate) mod extract;
mod flow;

use std::fmt;
use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::{from_fn_with_state, map_response};
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use tempro_core::{
    BookingDirectory, BookingStore, BusinessDirectory, Clock, Entropy, StorageHealth,
};

use self::dto::{
    AvailabilityDto, AvailabilityQuery, BookBody, BookedDto, BookingDto, BusinessDto,
    RescheduleBody,
};
use self::extract::{Body, ClientAddress, IdempotencyHeader, Params, SlugPath, TokenHeader};
use crate::error::ApiError;
use crate::protection::{Protection, limit};
use crate::public_url::PublicUrl;

/// The largest accepted request body.
pub(crate) const MAX_BODY_BYTES: usize = 16 * 1024;

/// The storage ports the public API needs.
pub trait BusinessStore:
    BusinessDirectory + BookingDirectory + BookingStore + StorageHealth + Clone + 'static
{
}

impl<T> BusinessStore for T where
    T: BusinessDirectory + BookingDirectory + BookingStore + StorageHealth + Clone + 'static
{
}

/// The public booking API over a storage adapter, a clock and a source of
/// randomness, with its protection against abuse.
#[derive(Clone)]
pub struct BusinessApi<S> {
    store: S,
    clock: Arc<dyn Clock>,
    entropy: Arc<dyn Entropy>,
    protection: Protection,
    public_url: Option<PublicUrl>,
    /// Whether somebody sends the emails this API leaves in the queue.
    emails: bool,
}

impl<S> BusinessApi<S> {
    /// Wires the API.
    pub fn new(
        store: S,
        clock: Arc<dyn Clock>,
        entropy: Arc<dyn Entropy>,
        protection: Protection,
    ) -> Self {
        Self {
            store,
            clock,
            entropy,
            protection,
            public_url: None,
            emails: false,
        }
    }

    /// Tells the API the address visitors open it at. Without it there are no
    /// QR codes.
    #[must_use]
    pub fn with_public_url(mut self, url: PublicUrl) -> Self {
        self.public_url = Some(url);
        self
    }

    /// Leaves a job in the queue for every email a customer should get. Only
    /// for a server whose workers send them.
    #[must_use]
    pub fn with_emails(mut self) -> Self {
        self.emails = true;
        self
    }

    pub(crate) const fn store(&self) -> &S {
        &self.store
    }

    pub(crate) const fn protection(&self) -> &Protection {
        &self.protection
    }

    pub(crate) const fn public_url(&self) -> Option<&PublicUrl> {
        self.public_url.as_ref()
    }
}

impl<S> fmt::Debug for BusinessApi<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BusinessApi").finish_non_exhaustive()
    }
}

pub(crate) fn routes<S: BusinessStore>(api: BusinessApi<S>) -> Router {
    Router::new()
        .route("/v1/businesses/{slug}", get(business::<S>))
        .route("/v1/businesses/{slug}/availability", get(availability::<S>))
        .route("/v1/businesses/{slug}/bookings", post(book::<S>))
        .route("/v1/businesses/{slug}/booking", get(view::<S>))
        .route("/v1/businesses/{slug}/booking/cancel", post(cancel::<S>))
        .route(
            "/v1/businesses/{slug}/booking/reschedule",
            post(reschedule::<S>),
        )
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        // Before the body is read and before the handlers use the store.
        .layer(from_fn_with_state(api.protection.clone(), limit))
        // Personal data, tokens and openings: nothing here may be cached.
        .layer(map_response(no_store))
        .with_state(api)
}

pub(crate) async fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn business<S: BusinessStore>(
    State(api): State<BusinessApi<S>>,
    SlugPath(slug): SlugPath,
) -> Result<Json<BusinessDto>, ApiError> {
    let business = api.business(&slug).await?;
    Ok(Json(BusinessDto::new(&business)))
}

async fn availability<S: BusinessStore>(
    State(api): State<BusinessApi<S>>,
    SlugPath(slug): SlugPath,
    Params(query): Params<AvailabilityQuery>,
) -> Result<Json<AvailabilityDto>, ApiError> {
    let period = query.period()?;
    let business = api.business(&slug).await?;
    let days = api
        .availability(&business, query.service_id(), query.staff_id(), period)
        .await?;
    Ok(Json(AvailabilityDto::new(&query, &business, &days)))
}

async fn book<S: BusinessStore>(
    State(api): State<BusinessApi<S>>,
    SlugPath(slug): SlugPath,
    ClientAddress(client): ClientAddress,
    IdempotencyHeader(key): IdempotencyHeader,
    Body(body): Body<BookBody>,
) -> Result<(StatusCode, Json<BookedDto>), ApiError> {
    let booked = api.book(&slug, &body.into_command()?, key, client).await?;
    Ok((StatusCode::CREATED, Json(BookedDto::new(&booked))))
}

async fn view<S: BusinessStore>(
    State(api): State<BusinessApi<S>>,
    SlugPath(slug): SlugPath,
    TokenHeader(token): TokenHeader,
) -> Result<Json<BookingDto>, ApiError> {
    let managed = api.manage(&slug, token.as_ref()).await?;
    Ok(Json(BookingDto::new(&managed.details, &managed.time_zone)))
}

async fn cancel<S: BusinessStore>(
    State(api): State<BusinessApi<S>>,
    SlugPath(slug): SlugPath,
    TokenHeader(token): TokenHeader,
    IdempotencyHeader(key): IdempotencyHeader,
) -> Result<Json<BookingDto>, ApiError> {
    let managed = api.manage(&slug, token.as_ref()).await?;
    let managed = api.cancel(managed, key).await?;
    Ok(Json(BookingDto::new(&managed.details, &managed.time_zone)))
}

async fn reschedule<S: BusinessStore>(
    State(api): State<BusinessApi<S>>,
    SlugPath(slug): SlugPath,
    TokenHeader(token): TokenHeader,
    IdempotencyHeader(key): IdempotencyHeader,
    body: Result<Body<RescheduleBody>, ApiError>,
) -> Result<Json<BookingDto>, ApiError> {
    // Who is asking comes before what they ask.
    let managed = api.manage(&slug, token.as_ref()).await?;
    let start = body?.0.start()?;
    let managed = api.reschedule(managed, start, key).await?;
    Ok(Json(BookingDto::new(&managed.details, &managed.time_zone)))
}
