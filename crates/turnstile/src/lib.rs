//! Cloudflare Turnstile adapter of [`HumanVerifier`].
//!
//! Sends the token of the customer to siteverify and fails closed: when
//! Cloudflare cannot be asked, or does not understand the question, the
//! answer is [`VerificationError::Unavailable`]. Neither the secret nor the
//! token is ever logged.
//!
//! [`VerificationError::Unavailable`]: tempro_core::VerificationError::Unavailable

#![warn(missing_docs)]

mod verdict;

use std::fmt;
use std::io;
use std::net::IpAddr;
use std::time::Duration;

use http_body_util::{BodyExt as _, Full, Limited};
use hyper::body::Bytes;
use hyper::header::{ACCEPT, CONTENT_TYPE};
use hyper::{Request, Uri};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::{TokioExecutor, TokioTimer};
use serde::Serialize;
use sha2::{Digest as _, Sha256};
use tempro_core::{HumanVerifier, IdempotencyKey, TenantId, Verification, VerificationFuture};
use uuid::{Builder, Uuid};

use crate::verdict::{Failure, Reply, judge};

const SITEVERIFY: &str = "https://challenges.cloudflare.com/turnstile/v0/siteverify";

/// Attempts per request: the first one and one more after a passing failure.
const ATTEMPTS: u32 = 2;

/// The largest reply read; real ones are a few hundred bytes.
const MAX_REPLY_BYTES: usize = 16 * 1024;

/// How long the customer may be kept waiting.
#[derive(Debug, Clone, Copy)]
struct Timeouts {
    /// For the TCP connection of one attempt.
    connect: Duration,
    /// For everything, the second attempt included.
    total: Duration,
}

const TIMEOUTS: Timeouts = Timeouts {
    connect: Duration::from_secs(3),
    total: Duration::from_secs(5),
};

/// The adapter could not be set up.
#[derive(Debug, thiserror::Error)]
pub enum SetupError {
    /// HTTPS needs the root certificates of the system.
    #[error("the root certificates of the system cannot be loaded")]
    RootCertificates(#[source] io::Error),
}

/// Verifies tokens with Cloudflare Turnstile.
pub struct Turnstile {
    client: Client<HttpsConnector<HttpConnector>, Full<Bytes>>,
    endpoint: Uri,
    secret: String,
    hostnames: Vec<String>,
    timeouts: Timeouts,
}

impl Turnstile {
    /// Verifies with the `secret` key of a widget. With `hostnames`, only
    /// tokens obtained on one of those sites are good.
    ///
    /// # Errors
    /// [`SetupError`] when the system has no root certificates.
    pub fn new(secret: String, hostnames: Vec<String>) -> Result<Self, SetupError> {
        let endpoint = Uri::from_static(SITEVERIFY);
        Self::with(secret, hostnames, endpoint, TIMEOUTS)
    }

    fn with(
        secret: String,
        hostnames: Vec<String>,
        endpoint: Uri,
        timeouts: Timeouts,
    ) -> Result<Self, SetupError> {
        let mut http = HttpConnector::new();
        http.enforce_http(false);
        http.set_connect_timeout(Some(timeouts.connect));
        #[expect(
            deprecated,
            reason = "ring lacks post-quantum key exchange; it is the provider sqlx uses too"
        )]
        let provider = rustls::crypto::ring::default_provider();
        let tls = HttpsConnectorBuilder::new()
            .with_provider_and_native_roots(provider)
            .map_err(SetupError::RootCertificates)?;
        // Only the tests talk to an endpoint without TLS.
        let schemes = if endpoint.scheme_str() == Some("http") {
            tls.https_or_http()
        } else {
            tls.https_only()
        };
        let client = Client::builder(TokioExecutor::new())
            .pool_timer(TokioTimer::new())
            .pool_idle_timeout(Duration::from_secs(30))
            // Attempts are counted here.
            .retry_canceled_requests(false)
            .build(schemes.enable_http1().wrap_connector(http));
        Ok(Self {
            client,
            endpoint,
            secret,
            hostnames,
            timeouts,
        })
    }

    async fn check(&self, request: Verification<'_>) -> Result<(), Failure> {
        let body = serde_json::to_vec(&Question {
            secret: &self.secret,
            response: request.token.expose(),
            remoteip: request.client,
            idempotency_key: idempotency_key(&request),
        })
        .map_err(|_| Failure::Misconfigured("the request cannot be written".to_owned()))?;
        let body = Bytes::from(body);
        let attempts = async {
            let mut outcome = self.ask(body.clone()).await;
            for _ in 1..ATTEMPTS {
                let Err(Failure::Transient(reason)) = outcome else {
                    break;
                };
                tracing::debug!(reason, "asking Turnstile again");
                outcome = self.ask(body.clone()).await;
            }
            outcome
        };
        tokio::time::timeout(self.timeouts.total, attempts)
            .await
            .unwrap_or(Err(Failure::Transient("timeout")))
    }

    /// One attempt. Errors carry fixed texts: those of the libraries may
    /// quote what was sent or received.
    async fn ask(&self, body: Bytes) -> Result<(), Failure> {
        let request = Request::post(self.endpoint.clone())
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "application/json")
            .body(Full::new(body))
            .map_err(|_| Failure::Misconfigured("the request cannot be built".to_owned()))?;
        let response = self
            .client
            .request(request)
            .await
            .map_err(|_| Failure::Transient("no connection"))?;
        let status = response.status();
        if status.is_server_error() {
            return Err(Failure::Transient("server error"));
        }
        let reply = Limited::new(response.into_body(), MAX_REPLY_BYTES)
            .collect()
            .await
            .map_err(|_| Failure::Transient("unreadable reply"))?
            .to_bytes();
        let reply: Reply =
            serde_json::from_slice(&reply).map_err(|_| Failure::Transient("unexpected reply"))?;
        match judge(&reply, &self.hostnames) {
            Ok(()) if !status.is_success() => Err(Failure::Transient("contradictory reply")),
            verdict => verdict,
        }
    }
}

impl HumanVerifier for Turnstile {
    fn verify<'a>(&'a self, request: Verification<'a>) -> VerificationFuture<'a> {
        Box::pin(async move {
            let outcome = self.check(request).await;
            match &outcome {
                Ok(()) => {}
                Err(Failure::Rejected) => tracing::debug!("Turnstile refused a token"),
                Err(Failure::Transient(reason)) => {
                    tracing::warn!(reason, "Turnstile is unavailable: the booking was refused");
                }
                Err(Failure::Misconfigured(code)) => tracing::error!(
                    code,
                    "Turnstile does not accept the requests of this server: every booking is \
                     refused until the configuration is fixed"
                ),
            }
            outcome.map_err(Into::into)
        })
    }
}

impl fmt::Debug for Turnstile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Turnstile")
            .field("hostnames", &self.hostnames)
            .finish_non_exhaustive()
    }
}

/// The body of a siteverify request.
#[derive(Serialize)]
struct Question<'a> {
    secret: &'a str,
    response: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    remoteip: Option<IpAddr>,
    idempotency_key: Uuid,
}

/// Names the request for Cloudflare, so that repeating it is not a second use
/// of the token. Without a key every request is a new one.
fn idempotency_key(request: &Verification<'_>) -> Uuid {
    request.key.map_or_else(Uuid::new_v4, |key| {
        derived_key(request.tenant, key, request.token.expose())
    })
}

fn derived_key(tenant: TenantId, key: IdempotencyKey, token: &str) -> Uuid {
    let digest: [u8; 32] = Sha256::new()
        .chain_update(b"tempro turnstile v1")
        .chain_update(tenant.as_uuid())
        .chain_update(key.as_uuid())
        .chain_update(token)
        .finalize()
        .into();
    let half = core::array::from_fn(|i| digest[i]);
    Builder::from_random_bytes(half).into_uuid()
}

#[cfg(test)]
mod tests;
