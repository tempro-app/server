//! Creating bookings.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::{Value, json};
use tempro_api::BusinessStore;
use tempro_core::ManageToken;
use tokio::task::JoinSet;
use uuid::Uuid;

use super::common::support::{Store, at};
use super::common::{Api, OTHER_PHONE, PHONE, router};
use super::failures::Reconfigured;

const NINE: &str = "2030-03-04T09:00:00+00:00";

pub(super) async fn a_booking_is_created_with_a_token<S: Store + BusinessStore>(store: S) {
    let api = Api::new(store.clone(), 2).await;
    let mut body = api.booking("+34 (600) 111-222", "2030-03-04T10:00:00+01:00");
    let chosen = api.business.fixture.id(1).as_uuid();
    body["staff_id"] = json!(chosen);
    let created = api.book(&body).await.ok(201);
    let token = created["manage_token"].as_str().expect("token");
    assert_eq!(token.len(), 64);
    let booking = &created["booking"];
    assert_eq!(
        *booking,
        json!({
            "id": booking["id"],
            "status": "confirmed",
            "start": NINE,
            "end": "2030-03-04T09:30:00+00:00",
            "time_zone": "UTC",
            "service": {
                "id": api.business.service.id.as_uuid(),
                "name": "Haircut",
                "duration_minutes": 30,
                "price": { "amount_minor": 1500, "currency": "EUR" },
            },
            "staff": { "id": chosen, "name": "Marta" },
            "customer": {
                "name": "Ana María",
                "phone": PHONE,
                "email": "ana@mail.example",
            },
            "manage_token_expires_at": "2030-03-11T09:30:00+00:00",
        })
    );
    let hash = ManageToken::parse(token).expect("token").hash();
    let stored = store.find_by_token(api.business.fixture.tenant, hash).await;
    let stored = stored.expect("lookup").expect("stored").appointment;
    assert_ne!(stored.id.as_uuid(), stored.booking.as_uuid());
    // What was answered is what was stored.
    assert_eq!(api.view(token).await.ok(200), *booking);
    assert_eq!(store.count_bookings(api.business.fixture.tenant).await, 1);

    // The email is optional, absent or null.
    let mut body = api.booking(OTHER_PHONE, "2030-03-04T11:00:00Z");
    body["customer"]["email"] = Value::Null;
    body["staff_id"] = Value::Null;
    let created = api.book(&body).await.ok(201);
    assert_eq!(created["booking"]["customer"]["email"], Value::Null);
}

pub(super) async fn without_a_choice_the_least_busy_professional_is_booked<S>(store: S)
where
    S: Store + BusinessStore,
{
    let api = Api::new(store, 2).await;
    let f = &api.business.fixture;
    // The second one has less work, but is busy at the first start of the day.
    for (who, phone, hour) in [(0, PHONE, "10"), (0, PHONE, "11"), (1, OTHER_PHONE, "08")] {
        let mut body = api.booking(phone, &format!("2030-03-04T{hour}:00:00Z"));
        body["staff_id"] = json!(f.id(who).as_uuid());
        api.book(&body).await.ok(201);
    }
    let (booking, _) = api.booked("+34600555666", "2030-03-04T15:00:00Z").await;
    assert_eq!(booking["staff"]["id"], json!(f.id(1).as_uuid()));
}

pub(super) async fn one_hundred_simultaneous_bookings_of_one_slot_make_one<S>(store: S)
where
    S: Store + BusinessStore,
{
    let api = Api::new(store.clone(), 1).await;
    let mut tasks = JoinSet::new();
    for i in 0..100 {
        let api = api.clone();
        tasks.spawn(async move {
            let phone = format!("+34600{i:06}");
            let reply = api.book(&api.booking(&phone, NINE)).await;
            let (status, code) = reply.code();
            (status, code.to_owned())
        });
    }
    let replies = tasks.join_all().await;
    let created = replies.iter().filter(|(status, _)| *status == 201).count();
    let lost = (409, "slot_unavailable".to_owned());
    assert_eq!(created, 1, "{replies:?}");
    assert_eq!(replies.iter().filter(|r| **r == lost).count(), 99);
    let tenant = api.business.fixture.tenant;
    assert_eq!(store.count_bookings(tenant).await, 1);
    assert_eq!(store.count_entries(tenant).await, 1);
}

pub(super) async fn a_lost_slot_comes_with_fresh_openings<S: Store + BusinessStore>(store: S) {
    let api = Api::new(store, 1).await;
    api.booked(PHONE, NINE).await;
    let reply = api.book(&api.booking(OTHER_PHONE, NINE)).await;
    assert_eq!(reply.code(), (409, "slot_unavailable"));
    let openings = &reply.body["error"]["openings"];
    let listed = api.availability("&from=2030-03-04&days=1").await.ok(200);
    assert_eq!(*openings, listed["days"][0]);
    let starts = openings["starts"].as_array().expect("starts");
    assert!(!starts.is_empty() && !starts.contains(&json!(NINE)));
}

pub(super) async fn a_start_that_was_never_offered_is_refused<S>(store: S)
where
    S: Store + BusinessStore,
{
    let api = Api::new(store.clone(), 1).await;
    for (start, expected) in [
        ("2030-03-04T09:01:00Z", (409, "slot_unavailable")),
        ("2030-03-04T09:00:30Z", (409, "slot_unavailable")),
        ("2030-03-04T23:00:00Z", (409, "slot_unavailable")),
        ("2030-02-20T09:00:00Z", (422, "outside_booking_window")),
        ("2031-03-20T09:00:00Z", (422, "outside_booking_window")),
    ] {
        let reply = api.book(&api.booking(PHONE, start)).await;
        assert_eq!(reply.code(), expected, "{start}");
    }
    // At both ends of the calendar nothing may break either.
    for start in ["-009999-01-02T09:00:00Z", "9999-12-30T09:00:00Z"] {
        let reply = api.book(&api.booking(PHONE, start)).await;
        assert_eq!(reply.status.as_u16(), 422, "{start}: {}", reply.body);
    }
    assert_eq!(store.count_bookings(api.business.fixture.tenant).await, 0);
}

pub(super) async fn a_phone_holds_a_limited_number_of_bookings<S>(store: S)
where
    S: Store + BusinessStore,
{
    let api = Api::new(store, 1).await;
    let (_, token) = api.booked(PHONE, NINE).await;
    api.booked(PHONE, "2030-03-04T10:00:00Z").await;
    // The same number, written in another way.
    let third = api.booking("+34 600-111-222", "2030-03-04T11:00:00Z");
    let reply = api.book(&third).await;
    assert_eq!(reply.code(), (409, "too_many_active_bookings"));
    api.cancel(&token).await.ok(200);
    api.book(&third).await.ok(201);
}

pub(super) async fn a_repeated_request_returns_the_same_booking_without_the_token<S>(store: S)
where
    S: Store + BusinessStore,
{
    let api = Api::new(store.clone(), 1).await;
    api.clock.set(at(7, 0));
    let key = Some(Uuid::new_v4());
    let body = api.booking(PHONE, NINE);
    let first = api.post("/bookings", None, key, Some(&body)).await.ok(201);
    // Moving it since does not change the answer to that request.
    let token = first["manage_token"].as_str().expect("token");
    api.reschedule(token, "2030-03-04T15:00:00Z").await.ok(200);

    // The slot has passed and the service is gone.
    api.clock.set(at(9, 1));
    let mut retired = api.business.service.clone();
    retired.active = false;
    store
        .save_service(api.business.fixture.tenant, retired)
        .await
        .expect("service");
    let mut same = body.clone();
    same["start"] = json!("2030-03-04T10:00:00+01:00");
    same["customer"]["phone"] = json!("+34 600 111 222");
    for body in [&body, &same] {
        let again = api.post("/bookings", None, key, Some(body)).await.ok(201);
        assert_eq!(again["booking"], first["booking"]);
        assert_eq!(again["manage_token"], Value::Null);
    }

    // Anything else under the same key is a mistake of the client.
    let changes: [fn(&mut Value); 5] = [
        |b| b["start"] = json!("2030-03-04T12:00:00Z"),
        |b| b["service_id"] = json!(Uuid::new_v4()),
        |b| b["staff_id"] = json!(Uuid::new_v4()),
        |b| b["customer"]["name"] = json!("Eva"),
        |b| b["customer"]["email"] = Value::Null,
    ];
    for change in changes {
        let mut other = body.clone();
        change(&mut other);
        let reply = api.post("/bookings", None, key, Some(&other)).await;
        assert_eq!(reply.code(), (422, "idempotency_key_reused"), "{other}");
    }
    assert_eq!(store.count_bookings(api.business.fixture.tenant).await, 1);
}

pub(super) async fn simultaneous_repeated_requests_make_one_booking<S>(store: S)
where
    S: Store + BusinessStore,
{
    let api = Api::new(store.clone(), 1).await;
    let key = Some(Uuid::new_v4());
    let mut tasks = JoinSet::new();
    for _ in 0..20 {
        let api = api.clone();
        tasks.spawn(async move {
            let body = api.booking(PHONE, NINE);
            api.post("/bookings", None, key, Some(&body)).await.ok(201)
        });
    }
    let replies = tasks.join_all().await;
    let tokens = replies.iter().filter(|r| r["manage_token"].is_string());
    assert_eq!(tokens.count(), 1);
    assert!(
        replies
            .iter()
            .all(|r| r["booking"] == replies[0]["booking"])
    );
    assert_eq!(store.count_bookings(api.business.fixture.tenant).await, 1);
}

pub(super) async fn a_configuration_change_is_retried_a_bounded_number_of_times<S>(store: S)
where
    S: Store + BusinessStore,
{
    let mut api = Api::new(store.clone(), 1).await;
    let changes = Arc::new(AtomicU32::new(0));
    let clock;
    (api.router, clock) = router(Reconfigured {
        store: store.clone(),
        changes: changes.clone(),
    });
    api.clock = clock;

    changes.store(2, Ordering::SeqCst);
    let (_, token) = api.booked(PHONE, NINE).await;
    changes.store(2, Ordering::SeqCst);
    api.reschedule(&token, "2030-03-04T10:00:00Z").await.ok(200);

    changes.store(u32::MAX, Ordering::SeqCst);
    let busy = (503, "temporarily_unavailable");
    let body = api.booking(OTHER_PHONE, NINE);
    assert_eq!(api.book(&body).await.code(), busy);
    let reply = api.reschedule(&token, "2030-03-04T11:00:00Z").await;
    assert_eq!(reply.code(), busy);
    let attempts = u32::MAX - changes.load(Ordering::SeqCst);
    assert!(attempts <= 10, "{attempts} attempts for two requests");
    assert_eq!(store.count_bookings(api.business.fixture.tenant).await, 1);
}
