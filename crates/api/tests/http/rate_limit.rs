//! The limit of requests per client address, through the whole router.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::body::{Body, Bytes};
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, header};
use http_body_util::{BodyExt as _, Full};
use tempro_api::{Protection, RateLimit, TrustedProxies};

use super::common::support::sqlite;
use super::common::{Api, Reply, router_protected, send};

const PROXY: &str = "10.0.0.2";

/// An API that allows 3 reads and 2 writes at once and hardly any more, so
/// no test depends on how long it takes.
async fn strict(proxies: &[&str]) -> (Api, impl Sized) {
    let env = sqlite().await;
    let mut api = Api::new(env.store.clone(), 1).await;
    let limit = |burst| RateLimit::new(burst, 1).expect("limit");
    let proxies = TrustedProxies::parse(proxies.iter().copied()).expect("proxies");
    let protection = Protection::new(limit(3), limit(2), proxies);
    (api.router, api.clock) = router_protected(env.store.clone(), protection);
    (api, env)
}

async fn call(api: &Api, method: Method, path: &str, peer: &str, forwarded: &[&str]) -> Reply {
    let mut request = Request::builder().method(method).uri(path);
    for line in forwarded {
        request = request.header("X-Forwarded-For", *line);
    }
    let mut request = request.body(Body::empty()).expect("request");
    let peer: IpAddr = peer.parse().expect("address");
    let peer = SocketAddr::new(peer, 4711);
    request.extensions_mut().insert(ConnectInfo(peer));
    send(&api.router, request).await
}

async fn read(api: &Api, peer: &str, forwarded: &[&str]) -> u16 {
    let reply = call(api, Method::GET, &api.path(""), peer, forwarded).await;
    reply.status.as_u16()
}

#[tokio::test]
async fn too_many_requests_are_refused_with_a_time_to_wait() {
    let (api, _env) = strict(&[]).await;
    for _ in 0..3 {
        assert_eq!(read(&api, "203.0.113.7", &[]).await, 200);
    }
    let refused = call(&api, Method::GET, &api.path(""), "203.0.113.7", &[]).await;
    assert_eq!(refused.code(), (429, "rate_limited"));
    let wait = refused.headers[header::RETRY_AFTER].to_str().expect("text");
    let wait: u64 = wait.parse().expect("whole seconds");
    assert!((1..=60).contains(&wait), "{wait}");
    // Someone else is not affected.
    assert_eq!(read(&api, "203.0.113.8", &[]).await, 200);
}

#[tokio::test]
async fn reads_and_writes_are_counted_apart_and_each_together() {
    let (api, _env) = strict(&[]).await;
    let me = "203.0.113.7";
    for (rest, expected) in [
        ("/booking/cancel", (401, "invalid_manage_token")),
        ("/bookings", (415, "unsupported_media_type")),
        ("/booking/reschedule", (429, "rate_limited")),
        ("/bookings", (429, "rate_limited")),
        ("/booking/cancel", (429, "rate_limited")),
    ] {
        let reply = call(&api, Method::POST, &api.path(rest), me, &[]).await;
        assert_eq!(reply.code(), expected, "{rest}");
    }
    for (rest, expected) in [
        ("", (200, "")),
        ("/availability", (422, "invalid_request")),
        ("/booking", (401, "invalid_manage_token")),
        ("", (429, "rate_limited")),
        ("/availability", (429, "rate_limited")),
        ("/booking", (429, "rate_limited")),
    ] {
        let reply = call(&api, Method::GET, &api.path(rest), me, &[]).await;
        assert_eq!(reply.code(), expected, "{rest}");
    }
}

#[tokio::test]
async fn the_operational_endpoints_are_never_limited() {
    let (api, _env) = strict(&[]).await;
    for _ in 0..4 {
        read(&api, "203.0.113.7", &[]).await;
    }
    for path in ["/healthz", "/readyz", "/v1/meta"] {
        for _ in 0..10 {
            let reply = call(&api, Method::GET, path, "203.0.113.7", &[]).await;
            assert_eq!(reply.status.as_u16(), 200, "{path}");
        }
    }
}

#[tokio::test]
async fn a_forged_header_does_not_evade_the_limit() {
    // Nobody is trusted, or the peer is not.
    for proxies in [&[][..], &[PROXY]] {
        let (api, _env) = strict(proxies).await;
        for n in 0..3 {
            let forged = format!("198.51.100.{n}");
            assert_eq!(read(&api, "203.0.113.7", &[&forged]).await, 200);
        }
        assert_eq!(read(&api, "203.0.113.7", &["198.51.100.9"]).await, 429);
    }
    // A proxy that appends to what the client sent.
    let (api, _env) = strict(&[PROXY]).await;
    for n in 0..3 {
        let forged = format!("198.51.100.{n}, 203.0.113.7");
        assert_eq!(read(&api, PROXY, &[&forged]).await, 200);
    }
    assert_eq!(
        read(&api, PROXY, &["198.51.100.9", "203.0.113.7"]).await,
        429
    );
}

#[tokio::test]
async fn clients_behind_a_trusted_proxy_are_told_apart() {
    let (api, _env) = strict(&["10.0.0.0/24"]).await;
    for client in ["203.0.113.7", "203.0.113.8"] {
        for _ in 0..3 {
            assert_eq!(read(&api, PROXY, &[client]).await, 200);
        }
        assert_eq!(read(&api, PROXY, &[client]).await, 429);
    }
}

#[tokio::test]
async fn without_a_known_address_everybody_shares_one_limit() {
    let (api, _env) = strict(&[]).await;
    for _ in 0..3 {
        api.get("").await.ok(200);
    }
    assert_eq!(api.get("").await.code(), (429, "rate_limited"));
}

#[tokio::test]
async fn a_refused_request_costs_neither_a_read_nor_a_lookup() {
    let (api, _env) = strict(&[]).await;
    for _ in 0..2 {
        api.cancel("x").await;
    }
    let read = Arc::new(AtomicBool::new(false));
    let seen = read.clone();
    let body = Full::new(Bytes::from_static(b"{}")).map_frame(move |frame| {
        seen.store(true, Ordering::SeqCst);
        frame
    });
    // An unknown business would be a 404 if it were looked up.
    let request = Request::post("/v1/businesses/nobody/bookings")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::new(body))
        .expect("request");
    let reply = send(&api.router, request).await;
    assert_eq!(reply.code(), (429, "rate_limited"));
    assert!(!read.load(Ordering::SeqCst), "the body was read");
}
