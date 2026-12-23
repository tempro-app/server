//! No token and no personal data in the logs, not even at the most verbose
//! level. A process of its own: the subscriber is global so that the threads
//! of the database drivers are captured too.

#![allow(clippy::expect_used)]

mod common;

use std::io::{self, Write};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::Request;
use common::support::{Store, postgres, sqlite};
use common::{
    Api, Counter, FakeVerifier, OTHER_PHONE, PHONE, router_protected, router_with_emails, send,
    site_key, unlimited,
};
use serde_json::json;
use tempro_api::{BusinessStore, Protection, RateLimit, TrustedProxies};
use tracing_subscriber::filter::LevelFilter;
use uuid::Uuid;

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Write for Capture {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().expect("logs").extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Refuses a client several times and returns its address.
async fn refuse<S: BusinessStore>(store: S) -> String {
    let once = RateLimit::new(1, 1).expect("limit");
    let protection = Protection::new(once, once, TrustedProxies::default());
    let (router, _) = router_protected(store, protection);
    for (method, path, expected) in [
        ("GET", "", 404),
        ("GET", "", 429),
        ("GET", "", 429),
        ("POST", "/bookings", 415),
        ("POST", "/bookings", 429),
    ] {
        let uri = format!("/v1/businesses/nobody{path}");
        let request = Request::builder().method(method).uri(uri);
        let mut request = request.body(Body::empty()).expect("request");
        let peer = SocketAddr::from(([203, 0, 113, 77], 4711));
        request.extensions_mut().insert(ConnectInfo(peer));
        assert_eq!(send(&router, request).await.status.as_u16(), expected);
    }
    "203.0.113.77".to_owned()
}

/// Every endpoint, with successes, rejections and failures. Returns what
/// must not be logged.
async fn exercise<S: Store + BusinessStore>(store: S) -> Vec<String> {
    let mut api = Api::new(store.clone(), 1).await;
    // With emails on, commands also store jobs.
    (api.router, _) = router_with_emails(store.clone(), Arc::new(Counter::default()));
    api.get("").await.ok(200);
    api.availability("&from=2030-03-04").await.ok(200);
    let (_, token) = api.booked(PHONE, "2030-03-04T09:00:00Z").await;
    let key = Some(Uuid::new_v4());
    let body = api.booking(OTHER_PHONE, "2030-03-04T10:00:00Z");
    for _ in 0..2 {
        api.post("/bookings", None, key, Some(&body)).await.ok(201);
    }
    api.view(&token).await.ok(200);
    api.reschedule(&token, "2030-03-04T10:00:00Z").await;
    api.reschedule(&token, "2030-03-04T11:00:00Z").await.ok(200);
    api.cancel(&token).await.ok(200);

    let mut wrong = api.booking("+34699888777 ext", "2030-03-04T12:00:00Z");
    wrong["customer"]["email"] = json!("secret.person");
    api.book(&wrong).await;
    wrong["customer"]["name"] = json!({ "unexpected": "Secret Person" });
    api.book(&wrong).await;
    let guess = "f".repeat(64);
    api.view(&guess).await;

    let verifier = Arc::new(FakeVerifier::default());
    let mut guarded = api.clone();
    let protection = unlimited().with_verifier(verifier, site_key());
    (guarded.router, _) = router_protected(store, protection);
    let mut body = api.booking("+34600777999", "2030-03-04T13:00:00Z");
    for (proof, expected) in [("bad-pr00f", 403), ("good-pr00f", 201)] {
        body["turnstile_token"] = json!(proof);
        guarded.book(&body).await.ok(expected);
    }
    vec![
        "pr00f".to_owned(),
        "600777999".to_owned(),
        token,
        guess,
        "600111222".to_owned(),
        "600333444".to_owned(),
        "699888777".to_owned(),
        "Ana".to_owned(),
        "ana@".to_owned(),
        "ecret".to_owned(),
    ]
}

#[tokio::test]
async fn logs_hold_no_token_and_no_personal_data() {
    let capture = Capture::default();
    let writer = capture.clone();
    tracing_subscriber::fmt()
        .with_max_level(LevelFilter::TRACE)
        .with_writer(move || writer.clone())
        .init();

    let env = sqlite().await;
    let mut secrets = exercise(env.store.clone()).await;
    secrets.push(refuse(env.store.clone()).await);
    env.store.pool().close().await;
    let mut servers = 1;
    if let Some(env) = postgres().await {
        secrets.extend(exercise(env.store.clone()).await);
        servers += 1;
    }

    let logs = String::from_utf8(capture.0.lock().expect("logs").clone()).expect("UTF-8");
    // The capture works: the API and the database driver are in it.
    assert_eq!(logs.matches("booking created").count(), 3 * servers);
    assert!(logs.contains("sqlx"), "the driver logs are captured");
    // One line for all the refusals of this minute.
    let refusals = logs
        .lines()
        .filter(|l| l.contains("TEMPRO_TRUSTED_PROXIES"));
    let refusals: Vec<_> = refusals.collect();
    assert_eq!(refusals.len(), 1, "{refusals:?}");
    assert!(refusals[0].contains("WARN"), "{refusals:?}");
    for secret in secrets {
        let line = logs.lines().find(|line| line.contains(&secret));
        assert!(line.is_none(), "{secret:?} was logged: {line:?}");
    }
}
