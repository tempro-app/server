//! Booking with proof of a person, against a verifier that is not real.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, header};
use serde_json::{Value, json};
use tempro_api::BusinessStore;
use tempro_core::{HumanVerifier, Verification, VerificationError, VerificationFuture};
use tokio::task::JoinSet;
use uuid::Uuid;

use super::common::support::{Store, sqlite};
use super::common::{Api, FakeVerifier, PHONE, router_protected, send, site_key, unlimited};

const NINE: &str = "2030-03-04T09:00:00Z";
const FAILED: (u16, &str) = (403, "verification_failed");
const UNAVAILABLE: (u16, &str) = (503, "verification_unavailable");

async fn guarded<S: Store + BusinessStore>(store: S) -> (Api, Arc<FakeVerifier>) {
    let verifier = Arc::new(FakeVerifier::default());
    let mut api = Api::new(store.clone(), 1).await;
    let protection = unlimited().with_verifier(verifier.clone(), site_key());
    (api.router, api.clock) = router_protected(store, protection);
    (api, verifier)
}

fn with_token(api: &Api, start: &str, token: impl Into<Value>) -> Value {
    let mut body = api.booking(PHONE, start);
    body["turnstile_token"] = token.into();
    body
}

pub(super) async fn a_booking_needs_a_verified_token<S: Store + BusinessStore>(store: S) {
    let (api, verifier) = guarded(store.clone()).await;
    assert_eq!(api.book(&api.booking(PHONE, NINE)).await.code(), FAILED);
    for missing in [Value::Null, json!(""), json!("  ")] {
        let reply = api.book(&with_token(&api, NINE, missing)).await;
        assert_eq!(reply.code(), FAILED);
    }
    assert_eq!(verifier.asked(), 0, "there is nothing to verify");
    let reply = api.book(&with_token(&api, NINE, "bad")).await;
    assert_eq!(reply.code(), FAILED);

    verifier.down.store(true, Ordering::SeqCst);
    let reply = api.book(&with_token(&api, NINE, "good-1")).await;
    assert_eq!(reply.code(), UNAVAILABLE);
    assert_eq!(reply.headers[header::RETRY_AFTER], "5");
    verifier.down.store(false, Ordering::SeqCst);
    let tenant = api.business.fixture.tenant;
    assert_eq!(store.count_bookings(tenant).await, 0);

    // The longest token there is.
    let longest = format!("good-{}", "x".repeat(2043));
    let created = api.book(&with_token(&api, NINE, longest.as_str())).await;
    let created = created.ok(201);
    // Without a key it is good for one booking.
    let again = with_token(&api, "2030-03-04T10:00:00Z", longest);
    assert_eq!(api.book(&again).await.code(), FAILED);
    assert_eq!(store.count_bookings(tenant).await, 1);

    // Everything else works without one.
    let asked = verifier.asked();
    let token = created["manage_token"].as_str().expect("token");
    api.get("").await.ok(200);
    api.view(token).await.ok(200);
    api.reschedule(token, "2030-03-04T11:00:00Z").await.ok(200);
    api.cancel(token).await.ok(200);
    assert_eq!(verifier.asked(), asked);
}

pub(super) async fn a_repeated_request_needs_no_new_token<S: Store + BusinessStore>(store: S) {
    let (api, verifier) = guarded(store.clone()).await;
    let key = Some(Uuid::new_v4());
    let body = with_token(&api, NINE, "good-1");
    let first = api.post("/bookings", None, key, Some(&body)).await.ok(201);
    assert_eq!(verifier.asked(), 1);
    verifier.down.store(true, Ordering::SeqCst);
    for token in [json!("good-1"), json!("another"), Value::Null] {
        let body = with_token(&api, NINE, token);
        let again = api.post("/bookings", None, key, Some(&body)).await.ok(201);
        assert_eq!(again["booking"], first["booking"]);
        assert_eq!(again["manage_token"], Value::Null);
    }
    let other = with_token(&api, "2030-03-04T10:00:00Z", "good-1");
    let reply = api.post("/bookings", None, key, Some(&other)).await;
    assert_eq!(reply.code(), (422, "idempotency_key_reused"));
    assert_eq!(verifier.asked(), 1, "a replay asks nobody");
}

pub(super) async fn simultaneous_repeated_requests_with_one_token_make_one_booking<S>(store: S)
where
    S: Store + BusinessStore,
{
    let (api, _) = guarded(store.clone()).await;
    let key = Some(Uuid::new_v4());
    let mut tasks = JoinSet::new();
    for _ in 0..20 {
        let api = api.clone();
        tasks.spawn(async move {
            let body = with_token(&api, NINE, "good-1");
            api.post("/bookings", None, key, Some(&body)).await.ok(201)
        });
    }
    let replies = tasks.join_all().await;
    let first = &replies[0]["booking"];
    assert!(replies.iter().all(|reply| reply["booking"] == *first));
    assert_eq!(store.count_bookings(api.business.fixture.tenant).await, 1);
}

/// While it refuses a request, an identical one makes the booking.
struct Twin {
    api: Api,
    key: Uuid,
    body: Value,
    error: VerificationError,
}

impl HumanVerifier for Twin {
    fn verify<'a>(&'a self, _: Verification<'a>) -> VerificationFuture<'a> {
        Box::pin(async move {
            let (key, body) = (Some(self.key), Some(&self.body));
            self.api.post("/bookings", None, key, body).await.ok(201);
            Err(self.error)
        })
    }
}

pub(super) async fn a_request_that_lost_its_token_to_its_twin_replays<S>(store: S)
where
    S: Store + BusinessStore,
{
    // The twin books through a router of its own, without verification.
    let direct = Api::new(store.clone(), 1).await;
    for (error, start) in [
        (VerificationError::Rejected, NINE),
        (VerificationError::Unavailable, "2030-03-04T10:00:00Z"),
    ] {
        let body = with_token(&direct, start, "spent");
        let key = Uuid::new_v4();
        let twin = Twin {
            api: direct.clone(),
            key,
            body: body.clone(),
            error,
        };
        let mut api = direct.clone();
        let protection = unlimited().with_verifier(Arc::new(twin), site_key());
        (api.router, _) = router_protected(store.clone(), protection);
        let reply = api.post("/bookings", None, Some(key), Some(&body)).await;
        assert_eq!(reply.ok(201)["manage_token"], Value::Null, "{error}");
    }
    assert_eq!(
        store.count_bookings(direct.business.fixture.tenant).await,
        2
    );
}

#[tokio::test]
async fn the_token_is_ignored_where_nothing_is_verified() {
    let env = sqlite().await;
    let api = Api::new(env.store.clone(), 1).await;
    api.book(&with_token(&api, NINE, "whatever")).await.ok(201);
}

#[tokio::test]
async fn an_invalid_request_spends_no_token() {
    let env = sqlite().await;
    let (api, verifier) = guarded(env.store.clone()).await;
    let invalid = with_token(&api, "tomorrow", "good-1");
    assert_eq!(api.book(&invalid).await.code(), (422, "invalid_request"));
    let nowhere = Request::post("/v1/businesses/nobody/bookings")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(with_token(&api, NINE, "good-1").to_string()));
    let reply = send(&api.router, nowhere.expect("request")).await;
    assert_eq!(reply.code(), (404, "business_not_found"));
    assert_eq!(verifier.asked(), 0);
}

#[tokio::test]
async fn the_verifier_learns_the_address_of_the_client() {
    let env = sqlite().await;
    let (api, verifier) = guarded(env.store.clone()).await;
    let mut request = Request::post(api.path("/bookings"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(with_token(&api, NINE, "good-1").to_string()))
        .expect("request");
    let peer: SocketAddr = "203.0.113.7:4711".parse().expect("address");
    request.extensions_mut().insert(ConnectInfo(peer));
    send(&api.router, request).await.ok(201);
    let clients = verifier.clients.lock().expect("clients").clone();
    assert_eq!(clients, [Some(peer.ip())]);
}
