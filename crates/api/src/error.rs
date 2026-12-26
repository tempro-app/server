//! The one shape of every error: a status, a stable machine code and a
//! message that is safe to show. Nothing received from the client is echoed
//! and nothing internal is revealed.

use axum::Json;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use tempro_core::{
    CustomerError, DayOffError, LimitError, OwnershipError, StorageError, TeamError,
    VerificationError,
};

use crate::business::dto::DayDto;

/// How long to wait when the verification service does not answer.
const VERIFICATION_RETRY_SECS: u64 = 5;

/// An error response.
#[derive(Debug)]
pub(crate) struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: &'static str,
    /// Fresh starts of the requested day, when the requested one is gone.
    openings: Option<DayDto>,
    /// Seconds until repeating the request can help.
    retry_after: Option<u64>,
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
                retry_after: None,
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
    /// To a customer, unknown, inactive and not performing the service look the
    /// same. The panel finds the inactive ones too.
    STAFF_NOT_FOUND = NOT_FOUND, "staff_not_found",
        "The professional does not exist or is not available for this.";
    DAY_OFF_NOT_FOUND = NOT_FOUND, "day_off_not_found", "The day off does not exist.";
    MEMBER_NOT_FOUND = NOT_FOUND, "member_not_found", "The business has no such member.";
    /// One that is over and one between others look the same as none.
    TRANSFER_NOT_FOUND = NOT_FOUND, "transfer_not_found",
        "There is no such offer of the ownership any more.";
    /// Missing, malformed, unknown, expired and foreign tokens all look the
    /// same.
    INVALID_MANAGE_TOKEN = UNAUTHORIZED, "invalid_manage_token",
        "The manage token is missing, invalid or expired.";
    /// Missing, unknown and ended sessions all look the same.
    NOT_SIGNED_IN = UNAUTHORIZED, "not_signed_in", "Sign in to the panel.";
    /// A member of the business whose role is not enough. Somebody who is no
    /// member gets [`ApiError::BUSINESS_NOT_FOUND`].
    FORBIDDEN = FORBIDDEN, "forbidden", "Your role in this business does not allow it.";
    /// The session is valid for everything else.
    RECENT_SIGN_IN_REQUIRED = FORBIDDEN, "recent_sign_in_required",
        "Sign in again with a new code, and repeat this within 10 minutes.";
    CROSS_SITE_REQUEST = FORBIDDEN, "cross_site_request",
        "The request does not come from a page of this server.";
    /// Missing, invalid, expired, spent and foreign proofs all look the same.
    VERIFICATION_FAILED = FORBIDDEN, "verification_failed",
        "The verification is missing, invalid or expired. Complete it again.";
    MALFORMED_JSON = BAD_REQUEST, "malformed_json", "The body is not valid JSON.";
    INVALID_IDEMPOTENCY_KEY = BAD_REQUEST, "invalid_idempotency_key",
        "The Idempotency-Key header must be one UUID.";
    INVALID_VERSION = BAD_REQUEST, "invalid_version",
        "The If-Match header must be one version of the configuration in quotes.";
    UNSUPPORTED_MEDIA_TYPE = UNSUPPORTED_MEDIA_TYPE, "unsupported_media_type",
        "The body must be sent as application/json.";
    PAYLOAD_TOO_LARGE = PAYLOAD_TOO_LARGE, "payload_too_large", "The body is too large.";
    INVALID_REQUEST = UNPROCESSABLE_ENTITY, "invalid_request",
        "A field is missing, unknown or has an invalid value.";
    INVALID_NAME = UNPROCESSABLE_ENTITY, "invalid_name",
        "The name must have 1 to 80 characters and no control characters.";
    /// Of a service or a professional. Those of customers are shorter.
    INVALID_DISPLAY_NAME = UNPROCESSABLE_ENTITY, "invalid_display_name",
        "The name must have 1 to 100 characters and no control characters.";
    INVALID_SERVICE = UNPROCESSABLE_ENTITY, "invalid_service",
        "A service lasts 1 to 720 minutes, with a buffer of 0 to 240, and costs 10000000 at most.";
    INVALID_SCHEDULE = UNPROCESSABLE_ENTITY, "invalid_schedule",
        "Each interval must end after it starts, without overlaps, and a weekday has 6 at most.";
    INVALID_DAY_OFF = UNPROCESSABLE_ENTITY, "invalid_day_off",
        "A day off has 1 to 366 days in order, has not ended, and ends within 1830 days.";
    INVALID_REASON = UNPROCESSABLE_ENTITY, "invalid_reason",
        "The reason must have 1 to 200 characters and no control characters.";
    INVALID_LOCALE = UNPROCESSABLE_ENTITY, "invalid_locale",
        "The locale must be a language tag such as es-ES, of 35 characters at most.";
    INVALID_BOOKING_POLICY = UNPROCESSABLE_ENTITY, "invalid_booking_policy",
        "Starts are offered every 5 to 240 minutes, from the minimum advance to a maximum that is not shorter and has at most 527040 minutes.";
    INVALID_CUSTOMER_POLICY = UNPROCESSABLE_ENTITY, "invalid_customer_policy",
        "The notice to cancel or move has 0 to 527040 minutes, and a phone holds 1 to 50 bookings.";
    INVALID_REMINDER = UNPROCESSABLE_ENTITY, "invalid_reminder",
        "A reminder is sent 1 to 168 whole hours before the appointment, or never with null.";
    /// An unknown one, or that of owner for somebody else.
    INVALID_ROLE = UNPROCESSABLE_ENTITY, "invalid_role",
        "The role must be admin or professional. The role of owner only changes hands with a transfer.";
    INVALID_PHONE = UNPROCESSABLE_ENTITY, "invalid_phone",
        "The phone must be international: +, the country code and 8 to 15 digits in total.";
    INVALID_EMAIL = UNPROCESSABLE_ENTITY, "invalid_email", "The email is not a valid address.";
    /// Wrong, expired, used and replaced codes, and too many attempts, all look
    /// the same.
    INVALID_SIGN_IN_CODE = UNPROCESSABLE_ENTITY, "invalid_sign_in_code",
        "The code is wrong or does not work any more. After several attempts, ask for another.";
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
    ALREADY_MEMBER = CONFLICT, "already_member",
        "The email is already a member of this business.";
    STAFF_ALREADY_LINKED = CONFLICT, "staff_already_linked",
        "Another member is this professional. Unlink that member first.";
    OWNER_REQUIRED = CONFLICT, "owner_required",
        "The owner of the business cannot be removed or get another role. Transfer the ownership first.";
    ALREADY_OWNER = CONFLICT, "already_owner", "This member is already the owner.";
    TRANSFER_PENDING = CONFLICT, "transfer_pending",
        "The ownership is already offered. Cancel that offer first.";
    /// Services, professionals, days off or members.
    LIMIT_REACHED = CONFLICT, "limit_reached",
        "The business has as many of these as it can have.";
    /// Nothing was written: whoever asks has not seen the last change.
    CONFIGURATION_CHANGED = PRECONDITION_FAILED, "configuration_changed",
        "The configuration has changed since it was read. Read it again and repeat the change.";
    VERSION_REQUIRED = PRECONDITION_REQUIRED, "version_required",
        "Send the version of the configuration the change is based on in If-Match.";
    RATE_LIMITED = TOO_MANY_REQUESTS, "rate_limited",
        "Too many requests from this address. Wait before trying again.";
    /// For any email, member or not.
    TOO_MANY_CODES = TOO_MANY_REQUESTS, "too_many_codes",
        "Too many codes were asked for with this email. Wait before asking again. This request did not cancel the last one.";
    SIGN_IN_UNAVAILABLE = SERVICE_UNAVAILABLE, "sign_in_unavailable",
        "This server cannot send emails, so nobody can sign in. Its operator has to set up a mail server.";
    VERIFICATION_UNAVAILABLE = SERVICE_UNAVAILABLE, "verification_unavailable",
        "The verification service does not answer. Nothing was booked. Try again.";
    TEMPORARILY_UNAVAILABLE = SERVICE_UNAVAILABLE, "temporarily_unavailable",
        "The server is busy. Try again.";
    /// A `500` because generic clients and proxies repeat a `502`, `503` or
    /// `504` on their own, and repeating without a key could act twice.
    OUTCOME_UNKNOWN = INTERNAL_SERVER_ERROR, "outcome_unknown",
        "The change may have been saved. Repeat it only with the same Idempotency-Key or If-Match.";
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

    /// Tells the client to wait `seconds` before it tries again.
    pub(crate) fn retry_after(self, seconds: u64) -> Self {
        Self {
            retry_after: Some(seconds),
            ..self
        }
    }

    pub(crate) const fn status(&self) -> StatusCode {
        self.status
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

impl From<LimitError> for ApiError {
    fn from(error: LimitError) -> Self {
        match error {
            LimitError::DurationTooLong | LimitError::BufferTooLong | LimitError::PriceTooHigh => {
                Self::INVALID_SERVICE
            }
            LimitError::TooManyIntervals => Self::INVALID_SCHEDULE,
            LimitError::DayOffTooLong | LimitError::DayOffEnded | LimitError::DayOffTooFarAhead => {
                Self::INVALID_DAY_OFF
            }
            LimitError::SlotStepOutOfRange | LimitError::AdvanceTooLong => {
                Self::INVALID_BOOKING_POLICY
            }
            LimitError::NoticeTooLong | LimitError::PhoneLimitTooHigh => {
                Self::INVALID_CUSTOMER_POLICY
            }
            LimitError::Full(_) => Self::LIMIT_REACHED,
        }
    }
}

impl From<DayOffError> for ApiError {
    fn from(error: DayOffError) -> Self {
        match error {
            DayOffError::InvertedDays => Self::INVALID_DAY_OFF,
            DayOffError::InvalidReason => Self::INVALID_REASON,
        }
    }
}

impl From<TeamError> for ApiError {
    fn from(error: TeamError) -> Self {
        match error {
            // Since the request was let in. The same as from now on.
            TeamError::NotAMember => Self::BUSINESS_NOT_FOUND,
            TeamError::Forbidden => Self::FORBIDDEN,
            TeamError::StaleVersion => Self::CONFIGURATION_CHANGED,
            TeamError::UnknownMember => Self::MEMBER_NOT_FOUND,
            TeamError::RoleNotGiven => Self::INVALID_ROLE,
            TeamError::OwnerStays => Self::OWNER_REQUIRED,
            TeamError::AlreadyMember => Self::ALREADY_MEMBER,
            TeamError::UnknownStaff => Self::STAFF_NOT_FOUND,
            TeamError::StaffTaken => Self::STAFF_ALREADY_LINKED,
            TeamError::Limit(limit) => limit.into(),
        }
    }
}

impl From<OwnershipError> for ApiError {
    fn from(error: OwnershipError) -> Self {
        match error {
            // Since the request was let in, as above.
            OwnershipError::NotAMember => Self::BUSINESS_NOT_FOUND,
            OwnershipError::Forbidden => Self::FORBIDDEN,
            OwnershipError::SignInNotRecent => Self::RECENT_SIGN_IN_REQUIRED,
            OwnershipError::UnknownMember => Self::MEMBER_NOT_FOUND,
            OwnershipError::AlreadyOwner => Self::ALREADY_OWNER,
            OwnershipError::AlreadyOffered => Self::TRANSFER_PENDING,
            OwnershipError::UnknownTransfer => Self::TRANSFER_NOT_FOUND,
            // Only whoever runs the server is told this.
            OwnershipError::NoOwner => Self::internal(&error),
            OwnershipError::Limit(limit) => limit.into(),
        }
    }
}

impl From<VerificationError> for ApiError {
    fn from(error: VerificationError) -> Self {
        match error {
            VerificationError::Rejected => Self::VERIFICATION_FAILED,
            VerificationError::Unavailable => {
                Self::VERIFICATION_UNAVAILABLE.retry_after(VERIFICATION_RETRY_SECS)
            }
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
            StorageError::StaleVersion => Self::CONFIGURATION_CHANGED,
            StorageError::UnknownService => Self::SERVICE_NOT_FOUND,
            StorageError::LimitExceeded(limit) => limit.into(),
            StorageError::AlreadyMember => Self::ALREADY_MEMBER,
            StorageError::Team(refused) => refused.into(),
            StorageError::Ownership(refused) => refused.into(),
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
            // A session travels in a cookie, for which no scheme is registered.
            let session = self.code == Self::NOT_SIGNED_IN.code;
            let scheme = HeaderValue::from_static(if session { "Cookie" } else { "Bearer" });
            response
                .headers_mut()
                .insert(header::WWW_AUTHENTICATE, scheme);
        }
        if let Some(seconds) = self.retry_after {
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, seconds.into());
        }
        response
    }
}

#[cfg(test)]
mod tests {
    use tempro_core::{
        DayOffReason, DisplayName, MAX_ACTIVE_PER_PHONE, MAX_ADVANCE, MAX_DAYS_OFF_AHEAD,
        MAX_DAYS_PER_DAY_OFF, MAX_INTERVALS_PER_DAY, MAX_NOTICE, MAX_PRICE_MINOR,
        MAX_SERVICE_BUFFER, MAX_SERVICE_DURATION, MAX_SLOT_STEP, MIN_SLOT_STEP, RECENT_SIGN_IN,
        ReminderLead,
    };

    use super::{ApiError, CODES};

    #[test]
    fn the_messages_state_the_limits_that_are_checked() {
        let (max, longest) = (MAX_INTERVALS_PER_DAY, MAX_SERVICE_DURATION.as_mins());
        let buffer = MAX_SERVICE_BUFFER.as_mins();
        let steps = (MIN_SLOT_STEP.as_mins(), MAX_SLOT_STEP.as_mins());
        let recent = RECENT_SIGN_IN.as_mins();
        let leads = (ReminderLead::MIN_HOURS, ReminderLead::MAX_HOURS);
        for (error, limits) in [
            (
                ApiError::RECENT_SIGN_IN_REQUIRED,
                format!("within {recent} minutes"),
            ),
            (
                ApiError::INVALID_DISPLAY_NAME,
                format!("1 to {} characters", DisplayName::MAX_CHARS),
            ),
            (
                ApiError::INVALID_REASON,
                format!("1 to {} characters", DayOffReason::MAX_CHARS),
            ),
            (ApiError::INVALID_SCHEDULE, format!("has {max} at most")),
            (ApiError::INVALID_SERVICE, format!("1 to {longest} minutes")),
            (ApiError::INVALID_SERVICE, format!("0 to {buffer}, ")),
            (
                ApiError::INVALID_SERVICE,
                format!("{MAX_PRICE_MINOR} at most"),
            ),
            (
                ApiError::INVALID_BOOKING_POLICY,
                format!("every {} to {} minutes", steps.0, steps.1),
            ),
            (
                ApiError::INVALID_BOOKING_POLICY,
                format!("most {} minutes", MAX_ADVANCE.as_mins()),
            ),
            (
                ApiError::INVALID_CUSTOMER_POLICY,
                format!("0 to {} minutes", MAX_NOTICE.as_mins()),
            ),
            (
                ApiError::INVALID_CUSTOMER_POLICY,
                format!("1 to {MAX_ACTIVE_PER_PHONE} bookings"),
            ),
            (
                ApiError::INVALID_REMINDER,
                format!("{} to {} whole hours", leads.0, leads.1),
            ),
            (
                ApiError::INVALID_DAY_OFF,
                format!("1 to {MAX_DAYS_PER_DAY_OFF} days"),
            ),
            (
                ApiError::INVALID_DAY_OFF,
                format!("within {MAX_DAYS_OFF_AHEAD} days"),
            ),
        ] {
            assert!(error.message.contains(&limits), "{limits}");
        }
    }

    #[test]
    fn the_contract_lists_exactly_these_codes() {
        let contract: serde_json::Value =
            serde_saphyr::from_str(include_str!("../../../api/openapi.yaml")).expect("YAML");
        let schema = &contract["components"]["schemas"]["Error"]["properties"]["error"];
        let listed = &schema["properties"]["code"]["enum"];
        assert_eq!(*listed, serde_json::json!(CODES));
    }
}
