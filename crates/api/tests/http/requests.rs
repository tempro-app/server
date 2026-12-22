//! Requests that are wrong in themselves.

use axum::body::Body;
use axum::http::{Request, header};
use serde_json::{Value, json};
use tempro_api::BusinessStore;

use super::common::support::Store;
use super::common::{Api, PHONE, send};

const NINE: &str = "2030-03-04T09:00:00Z";

/// Turns a valid body into an invalid one.
type Change = fn(&mut Value);

pub(super) async fn invalid_bodies_are_refused_in_one_shape<S: Store + BusinessStore>(store: S) {
    let api = Api::new(store.clone(), 1).await;
    let cases: [(Change, &str); 18] = [
        (|b| b["surprise"] = json!(1), "invalid_request"),
        (|b| b["customer"]["vip"] = json!(true), "invalid_request"),
        (|b| b["start"] = json!("tomorrow"), "invalid_request"),
        (
            |b| b["start"] = json!("2030-03-04T09:00:00"),
            "invalid_request",
        ),
        (|b| b["start"] = json!(12), "invalid_request"),
        (|b| b["service_id"] = json!("1"), "invalid_request"),
        (|b| b["staff_id"] = json!("anyone"), "invalid_request"),
        (|b| b["customer"] = Value::Null, "invalid_request"),
        (|b| *b = json!([]), "invalid_request"),
        (|b| b["turnstile_token"] = json!(7), "invalid_request"),
        (
            |b| b["turnstile_token"] = json!("x".repeat(2049)),
            "invalid_request",
        ),
        (|b| b["customer"]["name"] = json!("  "), "invalid_name"),
        (|b| b["customer"]["name"] = json!("A\nB"), "invalid_name"),
        (
            |b| b["customer"]["name"] = json!("x".repeat(81)),
            "invalid_name",
        ),
        (
            |b| b["customer"]["phone"] = json!("600111222"),
            "invalid_phone",
        ),
        (|b| b["customer"]["phone"] = json!("+1"), "invalid_phone"),
        (|b| b["customer"]["email"] = json!("ana"), "invalid_email"),
        (|b| b["customer"]["email"] = json!(""), "invalid_email"),
    ];
    for (change, code) in cases {
        let mut body = api.booking(PHONE, NINE);
        change(&mut body);
        let reply = api.book(&body).await;
        assert_eq!(reply.code(), (422, code), "{body}");
    }

    let (_, token) = api.booked(PHONE, NINE).await;
    for body in [
        json!({}),
        json!({ "start": "x" }),
        json!({ "start": NINE, "x": 1 }),
    ] {
        let reply = api
            .post("/booking/reschedule", Some(&token), None, Some(&body))
            .await;
        assert_eq!(reply.code(), (422, "invalid_request"), "{body}");
    }

    let valid = api.booking(PHONE, NINE).to_string();
    let padded = format!("{}{valid}", " ".repeat(16 * 1024));
    let json = Some("application/json");
    for (content_type, body, expected) in [
        (json, "{", (400, "malformed_json")),
        (json, "", (400, "malformed_json")),
        (None, valid.as_str(), (415, "unsupported_media_type")),
        (Some("text/plain"), &valid, (415, "unsupported_media_type")),
        (json, &padded, (413, "payload_too_large")),
    ] {
        for rest in ["/bookings", "/booking/reschedule"] {
            let mut request = Request::post(api.path(rest))
                .header(header::AUTHORIZATION, format!("Bearer {token}"));
            if let Some(content_type) = content_type {
                request = request.header(header::CONTENT_TYPE, content_type);
            }
            let request = request.body(Body::from(body.to_owned())).expect("request");
            assert_eq!(send(&api.router, request).await.code(), expected);
        }
    }
    assert_eq!(store.count_bookings(api.business.fixture.tenant).await, 1);

    // The limit itself is accepted.
    let valid = api.booking(PHONE, "2030-03-04T10:00:00Z").to_string();
    let largest = format!(
        "{valid:>width$}",
        width = 16 * 1024 - valid.len() + valid.chars().count()
    );
    assert_eq!(largest.len(), 16 * 1024);
    let request = Request::post(api.path("/bookings"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(largest));
    send(&api.router, request.expect("request")).await.ok(201);
}

pub(super) async fn invalid_queries_and_headers_are_refused<S: Store + BusinessStore>(store: S) {
    let api = Api::new(store, 1).await;
    for query in [
        "",
        "&from=2030-02-30",
        "&from=04-03-2030",
        "&from=20300304",
        "&from=2030-03-04T09:00:00",
        "&from=2030-03-04&days=0",
        "&from=2030-03-04&days=32",
        "&from=2030-03-04&days=-1",
        "&from=2030-03-04&days=300",
        "&from=2030-03-04&staff_id=",
        "&from=2030-03-04&page=2",
        "&from=2030-03-04&from=2030-03-05",
        "&from=9999-12-31",
    ] {
        let reply = api.availability(query).await;
        assert_eq!(reply.code(), (422, "invalid_request"), "{query}");
    }
    let from_only = api.get("/availability?from=2030-03-04").await;
    assert_eq!(from_only.code(), (422, "invalid_request"));
    let longest = api.availability("&from=2030-03-04&days=31").await.ok(200);
    assert_eq!(longest["days"].as_array().expect("days").len(), 31);

    let (_, token) = api.booked(PHONE, NINE).await;
    let uuid = "7f3c1e0a-5b52-4a3e-9d0f-2f6f0f1c9a11";
    for keys in [vec![""], vec!["abc"], vec![uuid, uuid]] {
        for rest in ["/bookings", "/booking/cancel", "/booking/reschedule"] {
            let mut request = Request::post(api.path(rest))
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .header(header::CONTENT_TYPE, "application/json");
            for key in &keys {
                request = request.header("Idempotency-Key", *key);
            }
            let body = api.booking(PHONE, NINE).to_string();
            let request = request.body(Body::from(body)).expect("request");
            let reply = send(&api.router, request).await;
            assert_eq!(reply.code(), (400, "invalid_idempotency_key"), "{keys:?}");
        }
    }

    let wrong_method = Request::delete(api.path("/booking")).body(Body::empty());
    let reply = send(&api.router, wrong_method.expect("request")).await;
    assert_eq!(reply.code(), (405, "method_not_allowed"));
    let reply = api.get("/nothing").await;
    assert_eq!(reply.code(), (404, "not_found"));
}
