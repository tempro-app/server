//! Protection against abuse: a limit of requests per client address, for the
//! public booking API and the panel together, and proof of a person before
//! booking.

use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Once};
use std::time::{Duration, Instant};

use axum::extract::{ConnectInfo, Request, State};
use axum::http::Method;
use axum::middleware::Next;
use axum::response::{IntoResponse as _, Response};
use tempro_core::{HumanVerifier, Throttle};

use crate::client::TrustedProxies;
use crate::error::ApiError;
use crate::rate_limit::{Limiter, RateLimit};

/// How the public booking API and that of the panel are protected. Its clones share the counters.
#[derive(Clone)]
pub struct Protection {
    proxies: TrustedProxies,
    limiters: Arc<Limiters>,
    verification: Option<(Arc<dyn HumanVerifier>, SiteKey)>,
}

/// The public key of a Turnstile widget. It is part of every booking page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiteKey(String);

/// A text that cannot be a site key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a site key has 10 to 100 letters, digits, hyphens and underscores")]
pub struct InvalidSiteKey;

impl SiteKey {
    /// Checks the shape only: Cloudflare does not document one.
    ///
    /// # Errors
    /// [`InvalidSiteKey`].
    pub fn parse(raw: &str) -> Result<Self, InvalidSiteKey> {
        let valid = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
        if !(10..=100).contains(&raw.len()) || !raw.bytes().all(valid) {
            return Err(InvalidSiteKey);
        }
        Ok(Self(raw.to_owned()))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

struct Limiters {
    reads: Limiter,
    writes: Limiter,
    /// Refused reads and writes, for the logs.
    refusals: Throttle<2>,
}

/// How often refusals are reported at most.
const REPORT_EVERY: Duration = Duration::from_mins(1);

/// The address of the client, for the handlers behind [`limit`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct Client(pub(crate) Option<IpAddr>);

impl Protection {
    /// Limits what every client reads and writes, each on its own. `proxies`
    /// says who is believed about the address of the client.
    #[must_use]
    pub fn new(reads: RateLimit, writes: RateLimit, proxies: TrustedProxies) -> Self {
        Self {
            proxies,
            limiters: Arc::new(Limiters {
                reads: Limiter::new(reads),
                writes: Limiter::new(writes),
                refusals: Throttle::new(REPORT_EVERY),
            }),
            verification: None,
        }
    }

    /// Also requires a new booking to be verified, with the proof of the
    /// widget of `site_key`.
    #[must_use]
    pub fn with_verifier(mut self, verifier: Arc<dyn HumanVerifier>, site_key: SiteKey) -> Self {
        self.verification = Some((verifier, site_key));
        self
    }

    pub(crate) fn verifier(&self) -> Option<&dyn HumanVerifier> {
        self.verification.as_ref().map(|(verifier, _)| &**verifier)
    }

    pub(crate) fn site_key(&self) -> Option<&SiteKey> {
        self.verification.as_ref().map(|(_, key)| key)
    }

    /// Counts `request`, or says how many seconds its client has to wait.
    pub(crate) fn admit(&self, request: &Request) -> Result<Client, u64> {
        let peer = request.extensions().get::<ConnectInfo<SocketAddr>>();
        let client =
            peer.map(|ConnectInfo(peer)| self.proxies.client(peer.ip(), request.headers()));
        if client.is_none() {
            static WARNED: Once = Once::new();
            WARNED.call_once(|| {
                tracing::error!("the address of the clients is unknown: they share one rate limit");
            });
        }
        let reads = matches!(*request.method(), Method::GET | Method::HEAD);
        let limiters = &self.limiters;
        let limiter = if reads {
            &limiters.reads
        } else {
            &limiters.writes
        };
        limiter.admit(client).inspect_err(|_| {
            let refused = [u64::from(reads), u64::from(!reads)];
            if let Some([reads, writes]) = limiters.refusals.record(refused, Instant::now()) {
                // Without addresses: they are personal data.
                tracing::warn!(
                    reads,
                    writes,
                    "requests refused by the rate limit since the last warning (if all clients \
                     are affected, check TEMPRO_TRUSTED_PROXIES)"
                );
            }
        })?;
        Ok(Client(client))
    }
}

impl fmt::Debug for Protection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Protection")
            .field("proxies", &self.proxies)
            .field("verifies", &self.verification.is_some())
            .finish_non_exhaustive()
    }
}

/// Middleware: refuses a client that asks too often before its body is read
/// or anything is looked up, and tells the handlers who it is.
pub(crate) async fn limit(
    State(protection): State<Protection>,
    mut request: Request,
    next: Next,
) -> Response {
    match protection.admit(&request) {
        Ok(client) => request.extensions_mut().insert(client),
        Err(seconds) => return ApiError::RATE_LIMITED.retry_after(seconds).into_response(),
    };
    next.run(request).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn site_keys_are_safe_to_put_in_a_page() {
        for key in [
            "1x00000000000000000000AA",
            "0x4AAAAAAA-b_C",
            &"a".repeat(100),
        ] {
            assert_eq!(SiteKey::parse(key).expect(key).as_str(), key);
        }
        for key in [
            "",
            "short",
            "0x4AAAA AAAAA",
            "0x4AAAAA\"><b>",
            &"a".repeat(101),
        ] {
            assert_eq!(SiteKey::parse(key), Err(InvalidSiteKey), "{key}");
        }
    }
}
