//! The public API over a real database, driven through its router.

#![allow(dead_code, unreachable_pub, clippy::expect_used, clippy::panic)]

pub mod openapi;
#[path = "../../../storage/tests/support/mod.rs"]
pub mod support;

use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode, header};
use http_body_util::BodyExt as _;
use jiff::Timestamp;
use serde_json::{Value, json};
use tempro_api::{
    AppState, BusinessApi, BusinessStore, PanelApi, PanelStore, Protection, PublicUrl, RateLimit,
    RoleSet, SiteKey, TrustedProxies, router_with_business, router_with_panel,
};
use tempro_core::{
    Clock, Entropy, EntropyError, HumanVerifier, IdempotencyKey, Verification, VerificationError,
    VerificationFuture,
};
use tower::ServiceExt as _;
use uuid::Uuid;

use self::support::Store;
use self::support::business::{Configured, business};

pub const PHONE: &str = "+34600111222";
pub const OTHER_PHONE: &str = "+34600333444";

/// A clock that only moves when told to.
#[derive(Debug, Clone)]
pub struct TestClock(Arc<Mutex<Timestamp>>);

impl TestClock {
    pub fn set(&self, now: Timestamp) {
        *self.0.lock().expect("clock") = now;
    }

    /// From now on, asking for the time panics.
    pub fn break_down(&self) {
        let clock = self.0.clone();
        let broken = std::thread::spawn(move || {
            let _held = clock.lock();
            panic!("expected by this test");
        });
        broken.join().expect_err("panics");
    }
}

impl Clock for TestClock {
    fn now(&self) -> Timestamp {
        *self.0.lock().expect("clock")
    }
}

/// Distinct, repeatable "random" bytes.
#[derive(Debug, Default)]
pub struct Counter(pub AtomicU64);

impl Entropy for Counter {
    fn random(&self) -> Result<[u8; 32], EntropyError> {
        let n = self.0.fetch_add(1, Ordering::Relaxed) + 1;
        let mut bytes = [0xab; 32];
        // Both halves differ: each one becomes an identifier.
        bytes[..8].copy_from_slice(&n.to_be_bytes());
        bytes[16..24].copy_from_slice(&(n | 1 << 63).to_be_bytes());
        Ok(bytes)
    }
}

/// Accepts the tokens it is told to, each one once: like Turnstile, the same
/// token under the same key is a repetition.
#[derive(Debug, Default)]
pub struct FakeVerifier {
    /// Tokens and the key they were spent with.
    pub spent: Mutex<Vec<(String, Option<IdempotencyKey>)>>,
    /// What the verifier was asked: the address of each client.
    pub clients: Mutex<Vec<Option<IpAddr>>>,
    /// Cannot be reached.
    pub down: AtomicBool,
}

impl FakeVerifier {
    pub fn asked(&self) -> usize {
        self.clients.lock().expect("clients").len()
    }

    fn judge(&self, request: &Verification<'_>) -> Result<(), VerificationError> {
        self.clients.lock().expect("clients").push(request.client);
        if self.down.load(Ordering::SeqCst) {
            return Err(VerificationError::Unavailable);
        }
        let token = request.token.expose();
        let mut spent = self.spent.lock().expect("spent");
        let repeated = spent
            .iter()
            .find(|(t, _)| t == token)
            .map(|(_, key)| key.is_some() && *key == request.key);
        match repeated {
            _ if !token.starts_with("good") => Err(VerificationError::Rejected),
            Some(false) => Err(VerificationError::Rejected),
            Some(true) => Ok(()),
            None => {
                spent.push((token.to_owned(), request.key));
                Ok(())
            }
        }
    }
}

impl HumanVerifier for FakeVerifier {
    fn verify<'a>(&'a self, request: Verification<'a>) -> VerificationFuture<'a> {
        Box::pin(async move { self.judge(&request) })
    }
}

/// The router and a configured business.
#[derive(Clone)]
pub struct Api {
    pub router: Router,
    pub clock: TestClock,
    pub business: Configured,
}

pub struct Reply {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Value,
}

impl Reply {
    pub fn code(&self) -> (u16, &str) {
        let code = self.body["error"]["code"].as_str().unwrap_or_default();
        (self.status.as_u16(), code)
    }

    #[track_caller]
    pub fn ok(self, status: u16) -> Value {
        assert_eq!(self.status.as_u16(), status, "{}", self.body);
        self.body
    }
}

pub fn router<S: BusinessStore>(store: S) -> (Router, TestClock) {
    router_with(store, Arc::new(Counter::default()), RoleSet::all())
}

pub fn router_with<S: BusinessStore>(
    store: S,
    entropy: Arc<dyn Entropy>,
    roles: RoleSet,
) -> (Router, TestClock) {
    build(store, entropy, roles, unlimited(), None)
}

/// A protection no test notices.
pub fn unlimited() -> Protection {
    let plenty = RateLimit::new(1_000_000, 1_000_000).expect("limit");
    Protection::new(plenty, plenty, TrustedProxies::default())
}

/// The published site key of Cloudflare that always passes.
pub fn site_key() -> SiteKey {
    SiteKey::parse("1x00000000000000000000AA").expect("site key")
}

pub fn router_protected<S: BusinessStore>(store: S, protection: Protection) -> (Router, TestClock) {
    // Other identifiers than those of the first router of the test.
    let entropy = Arc::new(Counter(AtomicU64::new(1 << 32)));
    build(store, entropy, RoleSet::all(), protection, None)
}

/// A router that knows the address visitors open it at.
pub fn router_public<S: BusinessStore>(
    store: S,
    protection: Protection,
    url: PublicUrl,
) -> (Router, TestClock) {
    let entropy = Arc::new(Counter::default());
    build(store, entropy, RoleSet::all(), protection, Some(url))
}

/// A router of a server that can send emails.
pub fn router_with_emails<S: BusinessStore>(
    store: S,
    entropy: Arc<dyn Entropy>,
) -> (Router, TestClock) {
    let (roles, email) = (RoleSet::all(), |api: BusinessApi<S>| api.with_emails());
    build_with(store, entropy, roles, unlimited(), None, email)
}

/// The address of [`panel_router`].
pub const ORIGIN: &str = "https://book.example";

/// A router with the panel, on a server that sends emails when `emails`. A
/// request for a code is answered without a delay.
pub fn panel_router<S: BusinessStore + PanelStore>(
    store: S,
    emails: bool,
    more: impl FnOnce(PanelApi<S>) -> PanelApi<S>,
) -> (Router, TestClock) {
    build_panel(store.clone(), store, emails, unlimited(), more)
}

pub fn panel_router_protected<S: BusinessStore + PanelStore>(
    store: S,
    protection: Protection,
) -> (Router, TestClock) {
    build_panel(store.clone(), store, true, protection, |panel| panel)
}

/// The panel over a store of its own, and the rest over `store`.
pub fn panel_router_over<S: BusinessStore, P: PanelStore>(
    store: S,
    panel: P,
) -> (Router, TestClock) {
    build_panel(store, panel, true, unlimited(), |panel| panel)
}

fn build_panel<S: BusinessStore, P: PanelStore>(
    store: S,
    members: P,
    emails: bool,
    protection: Protection,
    more: impl FnOnce(PanelApi<P>) -> PanelApi<P>,
) -> (Router, TestClock) {
    let clock = TestClock(Arc::new(Mutex::new(support::now())));
    let (time, entropy) = (Arc::new(clock.clone()), Arc::new(Counter::default()));
    let state = AppState::new("1.2.3", RoleSet::all());
    state.readiness().set(true);
    let (public, panel) = (time.clone(), time);
    let api = BusinessApi::new(store, public, entropy.clone(), unlimited());
    let url = PublicUrl::parse(ORIGIN).expect("url");
    let mut panel = PanelApi::new(members, panel, entropy, protection)
        .with_public_url(url)
        .with_code_reply_time(std::time::Duration::ZERO);
    if emails {
        panel = panel.with_emails();
    }
    (router_with_panel(state, api, more(panel)), clock)
}

fn build<S: BusinessStore>(
    store: S,
    entropy: Arc<dyn Entropy>,
    roles: RoleSet,
    protection: Protection,
    public_url: Option<PublicUrl>,
) -> (Router, TestClock) {
    build_with(store, entropy, roles, protection, public_url, |api| api)
}

fn build_with<S: BusinessStore>(
    store: S,
    entropy: Arc<dyn Entropy>,
    roles: RoleSet,
    protection: Protection,
    public_url: Option<PublicUrl>,
    more: impl FnOnce(BusinessApi<S>) -> BusinessApi<S>,
) -> (Router, TestClock) {
    let clock = TestClock(Arc::new(Mutex::new(support::now())));
    let state = AppState::new("1.2.3", roles);
    state.readiness().set(true);
    let mut api = BusinessApi::new(store, Arc::new(clock.clone()), entropy, protection);
    if let Some(url) = public_url {
        api = api.with_public_url(url);
    }
    (router_with_business(state, more(api)), clock)
}

/// Sends `request` and checks the response against the contract.
pub async fn send(router: &Router, request: Request<Body>) -> Reply {
    let method = request.method().to_string();
    let path = request.uri().to_string();
    let response = router.clone().oneshot(request).await.expect("infallible");
    let (parts, body) = response.into_parts();
    let bytes = body.collect().await.expect("body").to_bytes();
    let body: Value = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| panic!("{method} {path} -> {}: not JSON", parts.status));
    openapi::check(&method, &path, parts.status.as_u16(), &body);
    let routing_error = ["not_found", "method_not_allowed"]
        .contains(&body["error"]["code"].as_str().unwrap_or_default());
    let private = ["/v1/businesses/", "/v1/panel/"];
    if private.iter().any(|p| path.starts_with(p)) && !routing_error {
        assert_eq!(parts.headers[header::CACHE_CONTROL], "no-store", "{path}");
    }
    Reply {
        status: parts.status,
        headers: parts.headers,
        body,
    }
}

impl Api {
    pub async fn new<S: Store + BusinessStore>(store: S, staff: usize) -> Self {
        let business = business(&store, staff).await;
        let (router, clock) = router(store);
        Self {
            router,
            clock,
            business,
        }
    }

    pub fn path(&self, rest: &str) -> String {
        format!(
            "/v1/businesses/{}{rest}",
            self.business.settings.slug.as_str()
        )
    }

    pub async fn get(&self, rest: &str) -> Reply {
        let request = Request::get(self.path(rest)).body(Body::empty());
        send(&self.router, request.expect("request")).await
    }

    /// `extra` is appended to the query of the only service.
    pub async fn availability(&self, extra: &str) -> Reply {
        let service = self.business.service.id.as_uuid();
        self.get(&format!("/availability?service_id={service}{extra}"))
            .await
    }

    /// The body of a booking at `start` with whoever is free.
    pub fn booking(&self, phone: &str, start: &str) -> Value {
        json!({
            "service_id": self.business.service.id.as_uuid(),
            "start": start,
            "customer": { "name": "Ana María", "phone": phone, "email": "ana@mail.example" },
        })
    }

    pub async fn post(
        &self,
        rest: &str,
        token: Option<&str>,
        key: Option<Uuid>,
        body: Option<&Value>,
    ) -> Reply {
        let mut request = Request::post(self.path(rest));
        if let Some(token) = token {
            request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        if let Some(key) = key {
            request = request.header("Idempotency-Key", key.to_string());
        }
        let body = match body {
            Some(body) => {
                request = request.header(header::CONTENT_TYPE, "application/json");
                Body::from(body.to_string())
            }
            None => Body::empty(),
        };
        send(&self.router, request.body(body).expect("request")).await
    }

    pub async fn book(&self, body: &Value) -> Reply {
        self.post("/bookings", None, None, Some(body)).await
    }

    /// Books and returns the booking and its token.
    pub async fn booked(&self, phone: &str, start: &str) -> (Value, String) {
        let mut body = self.book(&self.booking(phone, start)).await.ok(201);
        let token = body["manage_token"].as_str().expect("token").to_owned();
        (body["booking"].take(), token)
    }

    pub async fn view(&self, token: &str) -> Reply {
        let request = Request::get(self.path("/booking"))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty());
        send(&self.router, request.expect("request")).await
    }

    pub async fn cancel(&self, token: &str) -> Reply {
        self.post("/booking/cancel", Some(token), None, None).await
    }

    pub async fn reschedule(&self, token: &str, start: &str) -> Reply {
        let body = json!({ "start": start });
        self.post("/booking/reschedule", Some(token), None, Some(&body))
            .await
    }
}
