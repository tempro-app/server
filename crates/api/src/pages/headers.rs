//! Security headers of the booking pages and their assets.

use axum::extract::State;
use axum::http::{HeaderName, HeaderValue};
use axum::response::Response;

/// Everything comes from this server, and nothing is inline. The form is sent
/// by the script, so it needs no `form-action`.
const POLICY: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; \
     connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// The same plus what the Turnstile widget needs
/// (<https://developers.cloudflare.com/turnstile/reference/content-security-policy/>).
const POLICY_WITH_TURNSTILE: &str = "default-src 'none'; \
     script-src 'self' https://challenges.cloudflare.com; \
     frame-src https://challenges.cloudflare.com; style-src 'self'; img-src 'self'; \
     connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

const OTHERS: [(&str, &str); 6] = [
    ("x-content-type-options", "nosniff"),
    ("x-frame-options", "DENY"),
    ("referrer-policy", "strict-origin-when-cross-origin"),
    (
        "permissions-policy",
        "camera=(), display-capture=(), geolocation=(), microphone=(), payment=(), usb=()",
    ),
    ("cross-origin-opener-policy", "same-origin"),
    ("cross-origin-resource-policy", "same-origin"),
];

#[derive(Debug, Clone, Copy)]
pub(super) struct Policy(&'static str);

impl Policy {
    pub(super) const fn new(turnstile: bool) -> Self {
        Self(if turnstile {
            POLICY_WITH_TURNSTILE
        } else {
            POLICY
        })
    }
}

pub(super) async fn secure(State(policy): State<Policy>, mut response: Response) -> Response {
    let headers = response.headers_mut();
    let policy = [("content-security-policy", policy.0)];
    for (name, value) in policy.into_iter().chain(OTHERS) {
        headers.insert(
            HeaderName::from_static(name),
            HeaderValue::from_static(value),
        );
    }
    response
}
