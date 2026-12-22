//! The port that tells people from programs before an anonymous booking.

use core::fmt;
use core::future::Future;
use core::net::IpAddr;
use core::pin::Pin;

use crate::ids::{IdempotencyKey, TenantId};

/// The proof of a completed challenge, as the customer sent it. It is good
/// for one use, so it never appears in `Debug` output.
#[derive(Clone, PartialEq, Eq)]
pub struct VerificationToken(String);

impl VerificationToken {
    /// Wraps what the customer sent.
    #[must_use]
    pub const fn new(token: String) -> Self {
        Self(token)
    }

    /// The token itself. Only for handing it to the verifier.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for VerificationToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("VerificationToken(redacted)")
    }
}

/// One request to verify.
#[derive(Debug, Clone, Copy)]
pub struct Verification<'a> {
    /// The proof.
    pub token: &'a VerificationToken,
    /// The business being booked. With `key` it names the request: a token
    /// spent on one business is not a repetition at another.
    pub tenant: TenantId,
    /// The key of the request, when it has one: the same token under the same
    /// key is a repetition, not a second use.
    pub key: Option<IdempotencyKey>,
    /// The address of the customer, when known.
    pub client: Option<IpAddr>,
}

/// Why a request was not verified.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum VerificationError {
    /// The proof is invalid, expired, already used or meant for something
    /// else.
    #[error("the verification was refused")]
    Rejected,
    /// Nobody could tell. Callers must not let the request through.
    #[error("the verification service is unavailable")]
    Unavailable,
}

/// The answer of a [`HumanVerifier`].
pub type VerificationFuture<'a> =
    Pin<Box<dyn Future<Output = Result<(), VerificationError>> + Send + 'a>>;

/// Decides whether a person is behind a request.
pub trait HumanVerifier: Send + Sync {
    /// Verifies one request. Bounded in time by the implementation.
    fn verify<'a>(&'a self, request: Verification<'a>) -> VerificationFuture<'a>;
}
