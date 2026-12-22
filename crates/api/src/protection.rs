//! Protection of the public booking API against abuse: a limit of requests
//! per client address, and proof of a person before booking.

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

/// How the public booking API is protected. Its clones share the counters.
#[derive(Clone)]
pub struct Protection {
    proxies: TrustedProxies,
    limiters: Arc<Limiters>,
    verifier: Option<Arc<dyn HumanVerifier>>,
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
            verifier: None,
        }
    }

    /// Also requires a new booking to be verified.
    #[must_use]
    pub fn with_verifier(mut self, verifier: Arc<dyn HumanVerifier>) -> Self {
        self.verifier = Some(verifier);
        self
    }

    pub(crate) fn verifier(&self) -> Option<&dyn HumanVerifier> {
        self.verifier.as_deref()
    }
}

impl fmt::Debug for Protection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Protection")
            .field("proxies", &self.proxies)
            .field("verifies", &self.verifier.is_some())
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
    let peer = request.extensions().get::<ConnectInfo<SocketAddr>>();
    let client =
        peer.map(|ConnectInfo(peer)| protection.proxies.client(peer.ip(), request.headers()));
    if client.is_none() {
        static WARNED: Once = Once::new();
        WARNED.call_once(|| {
            tracing::error!("the address of the clients is unknown: they share one rate limit");
        });
    }
    let reads = matches!(*request.method(), Method::GET | Method::HEAD);
    let limiters = &protection.limiters;
    let limiter = if reads {
        &limiters.reads
    } else {
        &limiters.writes
    };
    if let Err(seconds) = limiter.admit(client) {
        let refused = [u64::from(reads), u64::from(!reads)];
        if let Some([reads, writes]) = limiters.refusals.record(refused, Instant::now()) {
            // Without addresses: they are personal data.
            tracing::warn!(
                reads,
                writes,
                "requests refused by the rate limit since the last warning (if all clients are \
                 affected, check TEMPRO_TRUSTED_PROXIES)"
            );
        }
        return ApiError::RATE_LIMITED.retry_after(seconds).into_response();
    }
    request.extensions_mut().insert(Client(client));
    next.run(request).await
}
