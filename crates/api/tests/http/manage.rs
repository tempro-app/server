//! Managing a booking with its token.

use axum::body::Body;
use axum::http::{Request, header};
use serde_json::json;
use tempro_api::BusinessStore;
use uuid::Uuid;

use super::common::support::business::{business, professional};
use super::common::support::{Store, at, mins};
use super::common::{Api, OTHER_PHONE, PHONE, send};

const NOON: &str = "2030-03-04T12:00:00+00:00";
const THREE: &str = "2030-03-04T15:00:00+00:00";

pub(super) async fn a_token_views_moves_and_cancels_its_booking<S>(store: S)
where
    S: Store + BusinessStore,
{
    let api = Api::new(store, 1).await;
    let (booking, token) = api.booked(PHONE, NOON).await;
    let mut expected = booking.clone();

    let moved = api.reschedule(&token, THREE).await.ok(200);
    expected["start"] = json!(THREE);
    expected["end"] = json!("2030-03-04T15:30:00+00:00");
    expected["manage_token_expires_at"] = json!("2030-03-11T15:30:00+00:00");
    assert_eq!(moved, expected);
    assert_eq!(api.view(&token).await.ok(200), expected);
    // The old start is free again.
    api.booked(OTHER_PHONE, NOON).await;

    let cancelled = api.cancel(&token).await.ok(200);
    expected["status"] = json!("cancelled");
    assert_eq!(cancelled, expected);
    assert_eq!(api.view(&token).await.ok(200), expected);
    // Again, and even too late: it already is what was asked for.
    api.clock.set(at(14, 59));
    assert_eq!(api.cancel(&token).await.ok(200), expected);
}

pub(super) async fn every_wrong_token_gets_the_same_answer<S: Store + BusinessStore>(store: S) {
    let api = Api::new(store.clone(), 1).await;
    let (_, token) = api.booked(PHONE, NOON).await;
    let mut other = api.clone();
    other.business = business(&store, 1).await;

    let mut bodies = Vec::new();
    let headers = [
        None,
        Some(String::new()),
        Some("Bearer".to_owned()),
        Some("Bearer ".to_owned()),
        Some(format!("Basic {token}")),
        Some(token.clone()),
        Some(format!("Bearer {}", &token[1..])),
        Some(format!("Bearer {}", "0".repeat(64))),
        Some(format!("Bearer {token} {token}")),
    ];
    for header in headers {
        for (method, rest) in [
            ("GET", "/booking"),
            ("POST", "/booking/cancel"),
            // Before the (missing) body is looked at.
            ("POST", "/booking/reschedule"),
        ] {
            let mut request = Request::builder().method(method).uri(api.path(rest));
            if let Some(value) = &header {
                request = request.header(header::AUTHORIZATION, value);
            }
            let request = request.body(Body::empty()).expect("request");
            let reply = send(&api.router, request).await;
            assert_eq!(reply.code(), (401, "invalid_manage_token"), "{header:?}");
            assert_eq!(reply.headers[header::WWW_AUTHENTICATE], "Bearer");
            bodies.push(reply.body);
        }
    }
    // A valid token of another business.
    for reply in [
        other.view(&token).await,
        other.cancel(&token).await,
        other.reschedule(&token, THREE).await,
    ] {
        assert_eq!(reply.code(), (401, "invalid_manage_token"));
        bodies.push(reply.body);
    }
    // An expired one.
    api.clock.set(at(12, 30) + mins(7 * 24 * 60));
    bodies.push(api.view(&token).await.body);
    assert!(bodies.iter().all(|body| *body == bodies[0]));

    api.clock.set(at(0, 0));
    assert_eq!(api.view(&token).await.ok(200)["status"], "confirmed");
}

pub(super) async fn a_token_expires_a_week_after_the_appointment<S>(store: S)
where
    S: Store + BusinessStore,
{
    let api = Api::new(store, 1).await;
    let (_, token) = api.booked(PHONE, NOON).await;
    let expiry = |end| end + mins(7 * 24 * 60);
    let last_moment = expiry(at(12, 30)) - mins(1);
    api.clock.set(last_moment);
    api.view(&token).await.ok(200);
    api.clock.set(expiry(at(12, 30)));
    let reply = api.view(&token).await;
    assert_eq!(reply.code(), (401, "invalid_manage_token"));

    api.clock.set(at(0, 0));
    api.reschedule(&token, THREE).await.ok(200);
    api.clock.set(expiry(at(12, 30)));
    api.view(&token).await.ok(200);
    api.clock.set(expiry(at(15, 30)));
    assert_eq!(api.view(&token).await.status.as_u16(), 401);
}

pub(super) async fn late_changes_are_refused<S: Store + BusinessStore>(store: S) {
    let api = Api::new(store, 1).await;
    let (booking, token) = api.booked(PHONE, NOON).await;
    // Two hours of notice.
    api.clock.set(at(10, 1));
    let late = (409, "notice_too_short");
    assert_eq!(api.cancel(&token).await.code(), late);
    assert_eq!(api.reschedule(&token, THREE).await.code(), late);
    assert_eq!(api.view(&token).await.ok(200), booking);
    api.clock.set(at(10, 0));
    api.cancel(&token).await.ok(200);
}

pub(super) async fn a_cancelled_booking_cannot_be_moved<S: Store + BusinessStore>(store: S) {
    let api = Api::new(store, 1).await;
    let (_, token) = api.booked(PHONE, NOON).await;
    api.cancel(&token).await.ok(200);
    let reply = api.reschedule(&token, THREE).await;
    assert_eq!(reply.code(), (409, "booking_cancelled"));
}

pub(super) async fn a_booking_can_move_to_a_start_it_overlaps<S: Store + BusinessStore>(store: S) {
    let api = Api::new(store, 1).await;
    let (_, token) = api.booked(PHONE, NOON).await;
    let ten_past = "2030-03-04T12:10:00+00:00";
    let moved = api.reschedule(&token, ten_past).await.ok(200);
    assert_eq!(moved["start"], ten_past);

    // Refused starts keep the booking and list what it could move to, which
    // includes the time it holds.
    api.booked(OTHER_PHONE, THREE).await;
    let reply = api.reschedule(&token, THREE).await;
    assert_eq!(reply.code(), (409, "slot_unavailable"));
    let starts = &reply.body["error"]["openings"]["starts"];
    let starts = starts.as_array().expect("starts");
    assert!(starts.contains(&json!(ten_past)));
    assert!(!starts.contains(&json!(THREE)));
    let reply = api.reschedule(&token, "2031-03-20T09:00:00Z").await;
    assert_eq!(reply.code(), (422, "outside_booking_window"));
    assert_eq!(api.view(&token).await.ok(200)["start"], ten_past);
}

pub(super) async fn a_booking_cannot_move_to_a_professional_who_left<S>(store: S)
where
    S: Store + BusinessStore,
{
    let api = Api::new(store.clone(), 2).await;
    let (booking, token) = api.booked(PHONE, NOON).await;
    let f = &api.business.fixture;
    let who = (0..2)
        .map(|i| f.id(i))
        .find(|id| booking["staff"]["id"] == json!(id.as_uuid()))
        .expect("member");
    let mut left = professional(who, "Marta", &[api.business.service.id]);
    left.active = false;
    store
        .save_professional(f.tenant, left)
        .await
        .expect("professional");
    let reply = api.reschedule(&token, THREE).await;
    assert_eq!(reply.code(), (409, "slot_unavailable"));
    assert_eq!(reply.body["error"]["openings"]["starts"], json!([]));
    // What is wrong with the booking itself comes first.
    api.clock.set(at(10, 1));
    let late = api.reschedule(&token, THREE).await;
    assert_eq!(late.code(), (409, "notice_too_short"));
    // It can still be cancelled.
    api.clock.set(at(0, 0));
    api.cancel(&token).await.ok(200);
    let cancelled = api.reschedule(&token, THREE).await;
    assert_eq!(cancelled.code(), (409, "booking_cancelled"));
}

pub(super) async fn repeated_changes_replay<S: Store + BusinessStore>(store: S) {
    let api = Api::new(store, 1).await;
    let (_, token) = api.booked(PHONE, NOON).await;
    let (move_key, cancel_key) = (Some(Uuid::new_v4()), Some(Uuid::new_v4()));
    let to = |start: &str| json!({ "start": start });
    let reschedule = async |body| {
        api.post("/booking/reschedule", Some(&token), move_key, Some(&body))
            .await
    };
    let moved = reschedule(to(THREE)).await.ok(200);
    // Moved again without the key: the replay still tells what the first
    // request did, and does not move it back.
    api.reschedule(&token, NOON).await.ok(200);
    assert_eq!(reschedule(to(THREE)).await.ok(200), moved);
    assert_eq!(api.view(&token).await.ok(200)["start"], NOON);
    let reply = reschedule(to("2030-03-04T16:00:00Z")).await;
    assert_eq!(reply.code(), (422, "idempotency_key_reused"));

    for _ in 0..2 {
        let reply = api
            .post("/booking/cancel", Some(&token), cancel_key, None)
            .await;
        assert_eq!(reply.ok(200)["status"], "cancelled");
        api.clock.set(at(11, 59));
    }
}
