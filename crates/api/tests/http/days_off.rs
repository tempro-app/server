//! Days off through the panel, and what the customers notice of them.

use axum::body::Body;
use axum::http::{Method, Request, header};
use serde_json::{Value, json};
use tempro_api::{BusinessStore, PanelStore};

use super::common::support::{Store, ts};
use super::common::{Reply, send};
use super::configuration::Desk;

const MONDAY: &str = "2030-03-04";
const TUESDAY: &str = "2030-03-05";
const SECRET: &str = "hospital";

fn day_off(first: &str, last: &str) -> Value {
    json!({ "first_day": first, "last_day": last, "reason": SECRET })
}

impl<S: Store + BusinessStore + PanelStore> Desk<S> {
    async fn add(&mut self, body: Value) -> Reply {
        self.change(Method::POST, "days-off", Some(body)).await
    }

    /// Books as a customer does, each start with a phone of its own.
    fn book(&self, start: &str) -> impl Future<Output = Reply> + Send + use<S> {
        let digits: String = start.chars().filter(char::is_ascii_digit).collect();
        let body = json!({
            "service_id": self.service(),
            "start": start,
            "customer": { "name": "Ana", "phone": format!("+34{}", &digits[4..12]) },
        });
        let request = Request::post(format!("/v1/businesses/{}/bookings", self.slug))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()));
        let router = self.panel.router.clone();
        async move { send(&router, request.expect("request")).await }
    }
}

pub(super) async fn a_holiday_closes_the_business_until_it_is_removed<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store).await;
    let open = desk.starts(MONDAY, "").await;
    assert_eq!(open, 139);
    let booked = desk.book("2030-03-04T09:00:00Z").await.ok(201);
    let token = booked["manage_token"].as_str().expect("token").to_owned();

    let added = desk.add(day_off(MONDAY, MONDAY)).await.ok(201);
    let id = added["id"].as_str().expect("id").to_owned();
    assert_eq!(added["version"], 5);
    assert_eq!(added["affected_appointments"], 1);
    let stored = desk.configuration().await;
    let expected = json!({
        "id": id,
        "staff_id": null,
        "first_day": MONDAY,
        "last_day": MONDAY,
        "reason": SECRET,
    });
    assert_eq!(stored["days_off"], json!([expected]));

    // Not offered and not accepted, for a new booking or for the one there.
    assert_eq!(desk.starts(MONDAY, "").await, 0);
    assert_eq!(desk.starts(TUESDAY, "").await, 139);
    let refused = desk.book("2030-03-04T10:00:00Z").await;
    assert_eq!(refused.code(), (409, "slot_unavailable"));
    assert_eq!(refused.body["error"]["openings"]["starts"], json!([]));
    let own = async |method: &str, path: &str, body: Option<Value>| {
        let request = Request::builder()
            .method(method)
            .uri(format!("/v1/businesses/{}/booking{path}", desk.slug))
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json");
        let body = body.map_or(Body::empty(), |body| Body::from(body.to_string()));
        send(&desk.panel.router, request.body(body).expect("request")).await
    };
    let later = json!({ "start": "2030-03-04T12:00:00Z" });
    let refused = own("POST", "/reschedule", Some(later)).await;
    assert_eq!(refused.code(), (409, "slot_unavailable"));
    // The appointment stays, and can move to another day.
    let kept = own("GET", "", None).await.ok(200);
    assert_eq!(kept["status"], "confirmed");
    assert_eq!(kept["start"], "2030-03-04T09:00:00+00:00");
    let tuesday = json!({ "start": "2030-03-05T12:00:00Z" });
    own("POST", "/reschedule", Some(tuesday)).await.ok(200);

    let path = format!("days-off/{id}");
    let removed = desk.change(Method::DELETE, &path, None).await.ok(200);
    assert_eq!(removed, json!({ "version": 6 }));
    assert_eq!(desk.starts(MONDAY, "").await, open);
    let again = desk.change(Method::DELETE, &path, None).await;
    assert_eq!(again.code(), (404, "day_off_not_found"));
}

pub(super) async fn a_vacation_takes_only_that_professional_away<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store).await;
    let (service, marta) = (desk.service(), desk.staff());
    let luis = json!({
        "name": "Luis",
        "active": true,
        "service_ids": [service],
        "shifts": [{ "weekday": "monday", "start": "09:02", "end": "10:00" }],
    });
    let luis = desk.change(Method::POST, "staff", Some(luis)).await.ok(201);
    let luis = format!("&staff_id={}", luis["id"].as_str().expect("id"));
    let alone = desk.starts(MONDAY, &luis).await;
    desk.book("2030-03-05T09:00:00Z").await.ok(201);

    let mut vacation = day_off("2030-03-01", TUESDAY);
    vacation["staff_id"] = json!(marta);
    vacation["reason"] = Value::Null;
    let added = desk.add(vacation).await.ok(201);
    assert_eq!(added["affected_appointments"], 1);
    let stored = desk.configuration().await["days_off"][0].take();
    assert_eq!(stored["staff_id"], json!(marta));
    assert_eq!(stored["reason"], Value::Null);
    assert_eq!(desk.starts(MONDAY, &format!("&staff_id={marta}")).await, 0);
    // Luis keeps his starts, on the grid of the business.
    assert_eq!(desk.starts(MONDAY, &luis).await, alone);
    assert_eq!(desk.starts(MONDAY, "").await, alone);
    let booked = desk.book("2030-03-04T09:05:00Z").await.ok(201);
    assert_eq!(booked["booking"]["staff"]["name"], "Luis");
}

pub(super) async fn the_reason_never_leaves_the_panel<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store).await;
    for staff in [Value::Null, json!(desk.staff())] {
        let mut body = day_off(MONDAY, MONDAY);
        body["staff_id"] = staff;
        let added = desk.add(body).await.ok(201);
        assert!(!added.to_string().contains(SECRET));
    }
    let query = format!("/availability?service_id={}&from={MONDAY}", desk.service());
    for path in ["", &*query] {
        let public = desk.public(path).await.to_string();
        assert!(!public.contains(SECRET), "{public}");
        assert!(!public.contains("days_off"), "{public}");
    }
    let refused = desk.book("2030-03-04T10:00:00Z").await;
    assert!(!refused.body.to_string().contains(SECRET));
}

pub(super) async fn invalid_days_off_are_refused<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store).await;
    let with = |field: &str, value: Value| {
        let mut body = day_off(MONDAY, MONDAY);
        body[field] = value;
        body
    };
    let (bad, days, reason) = ("invalid_request", "invalid_day_off", "invalid_reason");
    for (body, expected) in [
        (day_off(TUESDAY, MONDAY), days),
        // Today is the first of March.
        (day_off("2030-02-01", "2030-02-28"), days),
        (day_off(MONDAY, "2031-03-05"), days),
        (day_off("2035-03-07", "2035-03-07"), days),
        (day_off("2030-3-04", MONDAY), bad),
        (day_off("20300304", MONDAY), bad),
        (day_off("2030-02-30", MONDAY), bad),
        (day_off("2030-03-04T00:00:00Z", MONDAY), bad),
        (with("reason", json!("x".repeat(201))), reason),
        (with("reason", json!("a\nb")), reason),
        (with("reason", json!(" ")), reason),
        (with("staff_id", json!("x")), bad),
        (with("affected", json!(1)), bad),
        (json!({ "first_day": MONDAY }), bad),
    ] {
        let refused = desk.add(body.clone()).await;
        assert_eq!(refused.code(), (422, expected), "{body}");
        assert!(!refused.body.to_string().contains(SECRET));
    }
    // The limits themselves.
    for (first, last) in [
        ("2030-03-01", "2030-03-01"),
        (MONDAY, "2031-03-04"),
        ("2035-03-05", "2035-03-05"),
    ] {
        desk.add(day_off(first, last)).await.ok(201);
    }
}

/// The panel gets those that matter, by their first day.
pub(super) async fn days_off_that_ended_are_not_listed<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store).await;
    for (first, last) in [
        (TUESDAY, TUESDAY),
        (MONDAY, MONDAY),
        ("2030-03-02", TUESDAY),
    ] {
        desk.add(day_off(first, last)).await.ok(201);
    }
    let mut listed = async |now: &str| {
        desk.panel.clock.set(ts(now));
        let found = desk.configuration().await;
        let days_off = found["days_off"].as_array().expect("days off");
        let first = days_off.iter().map(|day_off| day_off["first_day"].clone());
        first.collect::<Vec<_>>()
    };
    let all = ["2030-03-02", MONDAY, TUESDAY];
    assert_eq!(listed("2030-03-04T23:59:59Z").await, all);
    assert_eq!(
        listed("2030-03-05T00:00:00Z").await,
        ["2030-03-02", TUESDAY]
    );
    assert_eq!(listed("2030-03-06T00:00:00Z").await, Vec::<Value>::new());
}

/// Customers book while the business closes: each booking is counted or
/// refused, through the whole API.
pub(super) async fn bookings_and_a_day_off_at_the_same_time_agree<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store).await;
    let version = desk.version().await;
    let path = format!("businesses/{}/days-off", desk.slug);
    let mut browser = desk.browser.clone();
    let close = async {
        let headers = [("if-match", &*version)];
        let body = Some(day_off(MONDAY, MONDAY));
        let added = browser.send_with(Method::POST, &path, &headers, body).await;
        added.ok(201)["affected_appointments"]
            .as_u64()
            .expect("count")
    };
    let starts: Vec<_> = (9..19)
        .map(|h| format!("2030-03-04T{h:02}:00:00Z"))
        .collect();
    let bookings = starts.iter().map(|start| tokio::spawn(desk.book(start)));
    let bookings: Vec<_> = bookings.collect();
    let affected = close.await;
    let mut booked = 0;
    for booking in bookings {
        let reply = booking.await.expect("task");
        match reply.status.as_u16() {
            201 => booked += 1,
            _ => assert_eq!(reply.code(), (409, "slot_unavailable")),
        }
    }
    assert_eq!(booked, affected);
}
