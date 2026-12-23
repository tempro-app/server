//! Extractors whose rejections have the shape of every other error.

use std::convert::Infallible;
use std::net::IpAddr;

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{FromRequest, FromRequestParts, Query, RawPathParams, Request};
use axum::http::StatusCode;
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use serde::de::DeserializeOwned;
use tempro_core::{IdempotencyKey, ManageToken};
use uuid::Uuid;

use crate::error::ApiError;
use crate::protection::Client;

const IDEMPOTENCY_KEY: &str = "idempotency-key";

/// The `{slug}` of the path, not validated yet.
pub(crate) struct SlugPath(pub(crate) String);

impl<S: Send + Sync> FromRequestParts<S> for SlugPath {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, ApiError> {
        // Only fails for a segment that is not UTF-8, which is no slug.
        let params = RawPathParams::from_request_parts(parts, state).await;
        let params = params.map_err(|_| ApiError::BUSINESS_NOT_FOUND)?;
        // By name: a path may have more segments.
        let slug = params.iter().find(|(name, _)| *name == "slug");
        slug.map(|(_, slug)| Self(slug.to_owned()))
            .ok_or(ApiError::BUSINESS_NOT_FOUND)
    }
}

/// The query string.
pub(super) struct Params<T>(pub(super) T);

impl<T: DeserializeOwned, S: Send + Sync> FromRequestParts<S> for Params<T> {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, ApiError> {
        Query::from_request_parts(parts, state)
            .await
            .map(|Query(query)| Self(query))
            .map_err(|_| ApiError::INVALID_REQUEST)
    }
}

/// The JSON body.
pub(crate) struct Body<T>(pub(crate) T);

impl<T: DeserializeOwned, S: Send + Sync> FromRequest<S> for Body<T> {
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &S) -> Result<Self, ApiError> {
        // The rejection quotes the body, which holds personal data: only its
        // kind is used.
        match Json::from_request(request, state).await {
            Ok(Json(body)) => Ok(Self(body)),
            Err(JsonRejection::JsonDataError(_)) => Err(ApiError::INVALID_REQUEST),
            Err(JsonRejection::MissingJsonContentType(_)) => Err(ApiError::UNSUPPORTED_MEDIA_TYPE),
            Err(other) if other.status() == StatusCode::PAYLOAD_TOO_LARGE => {
                Err(ApiError::PAYLOAD_TOO_LARGE)
            }
            Err(_) => Err(ApiError::MALFORMED_JSON),
        }
    }
}

/// The address of the client, when it is known.
pub(super) struct ClientAddress(pub(super) Option<IpAddr>);

impl<S: Send + Sync> FromRequestParts<S> for ClientAddress {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Infallible> {
        let client = parts.extensions.get::<Client>();
        Ok(Self(client.and_then(|Client(address)| *address)))
    }
}

/// The optional `Idempotency-Key` header.
pub(super) struct IdempotencyHeader(pub(super) Option<IdempotencyKey>);

impl<S: Send + Sync> FromRequestParts<S> for IdempotencyHeader {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, ApiError> {
        let mut values = parts.headers.get_all(IDEMPOTENCY_KEY).iter();
        let key = match (values.next(), values.next()) {
            (None, _) => None,
            (Some(value), None) => {
                let key = value.to_str().ok().and_then(|v| Uuid::try_parse(v).ok());
                Some(key.ok_or(ApiError::INVALID_IDEMPOTENCY_KEY)?)
            }
            (Some(_), Some(_)) => return Err(ApiError::INVALID_IDEMPOTENCY_KEY),
        };
        Ok(Self(key.map(IdempotencyKey::new)))
    }
}

/// The manage token of `Authorization: Bearer <token>`. `None` when the
/// header is missing or malformed: the use case answers that exactly like an
/// unknown token.
pub(super) struct TokenHeader(pub(super) Option<ManageToken>);

impl<S: Send + Sync> FromRequestParts<S> for TokenHeader {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, ApiError> {
        let token = parts
            .headers
            .get(AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split_once(' '))
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
            .and_then(|(_, token)| ManageToken::parse(token.trim()));
        Ok(Self(token))
    }
}
