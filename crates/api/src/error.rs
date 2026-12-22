//! The one shape of every error: a status, a stable machine code and a
//! message that is safe to show. Nothing received from the client is echoed
//! and nothing internal is revealed.

use axum::Json;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use tempro_core::{CustomerError, StorageError};

use crate::business::dto::DayDto;

/// An error response.
#[derive(Debug)]
pub(crate) struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: &'static str,
    /// Fresh starts of the requested day, when the requested one is gone.
    openings: Option<DayDto>,
}

#[derive(Debug, Serialize)]
struct Body {
    error: Detail,
}

#[derive(Debug, Serialize)]
struct Detail {
    code: &'static str,
    message: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    openings: Option<DayDto>,
}

macro_rules! errors {
    ($($(#[$doc:meta])* $name:ident = $status:ident, $code:literal, $message:literal;)+) => {
        impl ApiError {$(
            $(#[$doc])*
            pub(crate) const $name: Self = Self {
                status: StatusCode::$status,
                code: $code,
                message: $message,
                openings: None,
            };
        )+}

        #[cfg(test)]
        const CODES: &[&str] = &[$($code),+];
    };
}

errors! {
    NOT_FOUND = NOT_FOUND, "not_found", "There is nothing at this address.";
    METHOD_NOT_ALLOWED = METHOD_NOT_ALLOWED, "method_not_allowed",
        "This address does not support the method.";
    BUSINESS_NOT_FOUND = NOT_FOUND, "business_not_found", "The business does not exist.";
    SERVICE_NOT_FOUND = NOT_FOUND, "service_not_found",
        "The business does not offer this service.";
    /// Unknown, inactive or not performing the service: all look the same.
    STAFF_NOT_FOUND = NOT_FOUND, "staff_not_found",
        "The professional does not exist or does not perform this service.";
    /// Missing, malformed, unknown, expired and foreign tokens all look the
    /// same.
    INVALID_MANAGE_TOKEN = UNAUTHORIZED, "invalid_manage_token",
        "The manage token is missing, invalid or expired.";
    MALFORMED_JSON = BAD_REQUEST, "malformed_json", "The body is not valid JSON.";
    INVALID_IDEMPOTENCY_KEY = BAD_REQUEST, "invalid_idempotency_key",
        "The Idempotency-Key header must be one UUID.";
    UNSUPPORTED_MEDIA_TYPE = UNSUPPORTED_MEDIA_TYPE, "unsupported_media_type",
        "The body must be sent as application/json.";
    PAYLOAD_TOO_LARGE = PAYLOAD_TOO_LARGE, "payload_too_large", "The body is too large.";
    INVALID_REQUEST = UNPROCESSABLE_ENTITY, "invalid_request",
        "A field is missing, unknown or has an invalid value.";
    INVALID_NAME = UNPROCESSABLE_ENTITY, "invalid_name",
        "The name must have 1 to 80 characters and no control characters.";
    INVALID_PHONE = UNPROCESSABLE_ENTITY, "invalid_phone",
        "The phone must be international: +, the country code and 8 to 15 digits in total.";
    INVALID_EMAIL = UNPROCESSABLE_ENTITY, "invalid_email", "The email is not a valid address.";
    IDEMPOTENCY_KEY_REUSED = UNPROCESSABLE_ENTITY, "idempotency_key_reused",
        "The Idempotency-Key was already used for a different request.";
    OUTSIDE_BOOKING_WINDOW = UNPROCESSABLE_ENTITY, "outside_booking_window",
        "The start is too soon or too far ahead for this business.";
    SLOT_UNAVAILABLE = CONFLICT, "slot_unavailable", "The start is no longer available.";
    TOO_MANY_ACTIVE_BOOKINGS = CONFLICT, "too_many_active_bookings",
        "The phone already holds the maximum number of upcoming bookings.";
    NOTICE_TOO_SHORT = CONFLICT, "notice_too_short",
        "It is too late to change the booking online. Contact the business.";
    BOOKING_CANCELLED = CONFLICT, "booking_cancelled",
        "The booking is cancelled and cannot be moved.";
    TEMPORARILY_UNAVAILABLE = SERVICE_UNAVAILABLE, "temporarily_unavailable",
        "The server is busy. Try again.";
    /// A `500` because generic clients and proxies repeat a `502`, `503` or
    /// `504` on their own, and repeating without a key could act twice.
    OUTCOME_UNKNOWN = INTERNAL_SERVER_ERROR, "outcome_unknown",
        "The change may have been saved. Repeat it only with the same Idempotency-Key.";
    INTERNAL = INTERNAL_SERVER_ERROR, "internal_error", "Something went wrong on the server.";
}

impl ApiError {
    /// [`ApiError::SLOT_UNAVAILABLE`] with what is still open that day.
    pub(crate) fn slot_unavailable(openings: DayDto) -> Self {
        Self {
            openings: Some(openings),
            ..Self::SLOT_UNAVAILABLE
        }
    }

    /// Logs `error` and hides it behind a generic response.
    pub(crate) fn internal(error: &dyn std::fmt::Display) -> Self {
        tracing::error!(%error, "request failed");
        Self::INTERNAL
    }
}

impl From<CustomerError> for ApiError {
    fn from(error: CustomerError) -> Self {
        match error {
            CustomerError::InvalidName => Self::INVALID_NAME,
            CustomerError::InvalidPhone => Self::INVALID_PHONE,
            CustomerError::InvalidEmail => Self::INVALID_EMAIL,
        }
    }
}

/// Every storage error except [`StorageError::Rejected`] and
/// [`StorageError::StaleConfiguration`], which the flows handle first.
impl From<StorageError> for ApiError {
    fn from(error: StorageError) -> Self {
        match error {
            StorageError::PayloadMismatch => Self::IDEMPOTENCY_KEY_REUSED,
            StorageError::PhoneLimitReached => Self::TOO_MANY_ACTIVE_BOOKINGS,
            StorageError::NoticeTooShort => Self::NOTICE_TOO_SHORT,
            StorageError::NotActive => Self::BOOKING_CANCELLED,
            StorageError::Unavailable(_) => {
                tracing::warn!(%error, "storage temporarily unavailable");
                Self::TEMPORARILY_UNAVAILABLE
            }
            StorageError::OutcomeUnknown(_) => {
                tracing::error!(%error, "a change may or may not be stored");
                Self::OUTCOME_UNKNOWN
            }
            other => Self::internal(&other),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let body = Json(Body {
            error: Detail {
                code: self.code,
                message: self.message,
                openings: self.openings,
            },
        });
        let mut response = (self.status, body).into_response();
        if self.status == StatusCode::UNAUTHORIZED {
            response
                .headers_mut()
                .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        }
        response
    }
}

#[cfg(test)]
mod tests {
    use super::CODES;

    #[test]
    fn the_contract_lists_exactly_these_codes() {
        let contract: serde_json::Value =
            serde_saphyr::from_str(include_str!("../../../api/openapi.yaml")).expect("YAML");
        let schema = &contract["components"]["schemas"]["Error"]["properties"]["error"];
        let listed = &schema["properties"]["code"]["enum"];
        assert_eq!(*listed, serde_json::json!(CODES));
    }
}
