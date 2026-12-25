//! Managing the business from the panel: services, professionals and hours.
//! The days off, and who gets in, have their own modules.

use axum::body::Body;
use axum::http::{Method, Request};
use serde_json::{Value, json};
use tempro_api::{BusinessStore, PanelStore};
use tempro_core::{Collection, TenantId};
use uuid::Uuid;

use super::browser::{Browser, Panel};
use super::common::support::Store;
use super::common::support::business::{configuration, haircut};
use super::common::{Reply, send};

/// The signed-in owner of a business with one service and one professional.
pub(super) struct Desk<S> {
    pub(super) panel: Panel<S>,
    pub(super) browser: Browser,
    pub(super) slug: String,
}

impl<S: Store + BusinessStore + PanelStore> Desk<S> {
    pub(super) async fn new(store: S) -> Self {
        let panel = Panel::new(store).await;
        let browser = panel.signed_in(Browser::new(&panel.router)).await;
        let slug = panel.business.settings.slug.as_str().to_owned();
        Self {
            panel,
            browser,
            slug,
        }
    }

    pub(super) fn tenant(&self) -> TenantId {
        self.panel.tenant()
    }

    pub(super) async fn configuration(&mut self) -> Value {
        let path = format!("businesses/{}/configuration", self.slug);
        self.browser.send(Method::GET, &path, None).await.ok(200)
    }

    /// A change based on `version`.
    pub(super) async fn try_change(
        &mut self,
        version: &str,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Reply {
        let path = format!("businesses/{}/{path}", self.slug);
        let headers = [("if-match", version)];
        self.browser.send_with(method, &path, &headers, body).await
    }

    /// A change based on what is stored now.
    pub(super) async fn change(
        &mut self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Reply {
        let version = self.version().await;
        self.try_change(&version, method, path, body).await
    }

    pub(super) async fn version(&mut self) -> String {
        format!("\"{}\"", self.configuration().await["version"])
    }

    pub(super) fn staff(&self) -> Uuid {
        self.panel.business.fixture.id(0).as_uuid()
    }

    pub(super) fn service(&self) -> Uuid {
        self.panel.business.service.id.as_uuid()
    }

    /// What a visitor sees.
    pub(super) async fn public(&self, rest: &str) -> Value {
        let path = format!("/v1/businesses/{}{rest}", self.slug);
        let request = Request::get(path).body(Body::empty());
        send(&self.panel.router, request.expect("request"))
            .await
            .ok(200)
    }

    pub(super) async fn starts(&self, date: &str, extra: &str) -> usize {
        let query = format!(
            "/availability?service_id={}&from={date}&days=1{extra}",
            self.service()
        );
        let found = self.public(&query).await;
        found["days"][0]["starts"].as_array().expect("starts").len()
    }
}

pub(super) fn service_body() -> Value {
    json!({
        "name": "Afeitado",
        "active": true,
        "duration_minutes": 45,
        "buffer_minutes": 10,
        "price": { "amount_minor": 1250 },
    })
}

pub(super) fn staff_body(services: &[Uuid]) -> Value {
    json!({
        "name": "Luis",
        "active": true,
        "service_ids": services,
        "shifts": [{ "weekday": "monday", "start": "09:00", "end": "14:00" }],
    })
}

/// Another value than that of a new business in every field.
pub(super) fn settings_body() -> Value {
    json!({
        "name": "Barbería Ñandú",
        "locale": "en-GB",
        "slot_step_minutes": 30,
        "buffer_policy": "within_working_hours",
        "min_advance_minutes": 90,
        "max_advance_minutes": 64_800,
        "min_notice_minutes": 240,
        "max_active_per_phone": 7,
        "emails": {
            "confirmation": false,
            "rescheduled": false,
            "cancelled": false,
            "reminder_hours": 3,
        },
    })
}

pub(super) fn holiday() -> Value {
    json!({ "first_day": "2030-03-04", "last_day": "2030-03-04" })
}

/// Every endpoint with a valid request. All work but the last one: the owner
/// stays.
pub(super) fn endpoints<S: Store + BusinessStore + PanelStore>(
    desk: &Desk<S>,
    day_off: &str,
) -> Vec<(Method, String, Option<Value>)> {
    let (service, staff, owner) = (desk.service(), desk.staff(), desk.panel.owner);
    vec![
        (Method::GET, "configuration".to_owned(), None),
        (Method::POST, "services".to_owned(), Some(service_body())),
        (
            Method::PUT,
            format!("services/{service}"),
            Some(service_body()),
        ),
        (
            Method::POST,
            "staff".to_owned(),
            Some(staff_body(&[service])),
        ),
        (
            Method::PUT,
            format!("staff/{staff}"),
            Some(staff_body(&[service])),
        ),
        (
            Method::PUT,
            "hours".to_owned(),
            Some(json!({ "opening_hours": [] })),
        ),
        (Method::PUT, "settings".to_owned(), Some(settings_body())),
        (Method::POST, "days-off".to_owned(), Some(holiday())),
        (Method::DELETE, format!("days-off/{day_off}"), None),
        (Method::GET, "members".to_owned(), None),
        (
            Method::POST,
            "members".to_owned(),
            Some(
                json!({ "email": "new@salon.example", "role": "professional", "staff_id": staff }),
            ),
        ),
        (
            Method::PUT,
            format!("members/{owner}"),
            Some(json!({ "role": "owner", "staff_id": staff })),
        ),
        (Method::DELETE, format!("members/{owner}"), None),
    ]
}

/// Those that change something.
pub(super) fn changes<S: Store + BusinessStore + PanelStore>(
    desk: &Desk<S>,
    day_off: &str,
) -> impl Iterator<Item = (Method, String, Option<Value>)> + use<S> {
    let endpoints = endpoints(desk, day_off).into_iter();
    endpoints.filter(|(method, ..)| method != Method::GET)
}

pub(super) async fn new_holiday<S: Store + BusinessStore + PanelStore>(
    desk: &mut Desk<S>,
) -> String {
    let added = desk.change(Method::POST, "days-off", Some(holiday())).await;
    added.ok(201)["id"].as_str().expect("id").to_owned()
}

pub(super) async fn the_owner_sees_the_whole_configuration<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store).await;
    let (service, staff, slug) = (desk.service(), desk.staff(), desk.slug.clone());
    let mut found = desk.configuration().await;
    assert_eq!(found["version"], 4);
    let hours = found["opening_hours"].take();
    let hours = hours.as_array().expect("hours");
    let monday = json!({ "weekday": "monday", "start": "08:00", "end": "20:00" });
    assert_eq!(hours.len(), 7);
    assert_eq!(hours[0], monday);
    assert_eq!(hours[6]["weekday"], "sunday");
    let shifts = found["staff"][0]["shifts"].take();
    assert_eq!(shifts.as_array().expect("shifts"), hours);
    assert_eq!(
        found,
        json!({
            "version": 4,
            "slug": slug,
            "time_zone": "UTC",
            "currency": "EUR",
            "settings": {
                "name": "Test barber",
                "locale": "es-ES",
                "slot_step_minutes": 5,
                "buffer_policy": "may_exceed_closing",
                "min_advance_minutes": 0,
                "max_advance_minutes": 525_600,
                "min_notice_minutes": 120,
                "max_active_per_phone": 2,
                "emails": {
                    "confirmation": true,
                    "rescheduled": true,
                    "cancelled": true,
                    "reminder_hours": 24,
                },
            },
            "emails_available": true,
            "opening_hours": null,
            "services": [{
                "id": service,
                "name": "Haircut",
                "active": true,
                "duration_minutes": 30,
                "buffer_minutes": 0,
                "price": { "amount_minor": 1500, "currency": "EUR" },
            }],
            "staff": [{
                "id": staff,
                "name": "Marta",
                "active": true,
                "service_ids": [service],
                "shifts": null,
            }],
            "days_off": [],
        })
    );
}

pub(super) async fn services_are_added_replaced_and_deactivated<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store).await;
    let added = desk
        .change(Method::POST, "services", Some(service_body()))
        .await;
    let added = added.ok(201);
    assert_eq!(added["version"], 5);
    let id = added["id"].as_str().expect("id").to_owned();
    let stored = desk.configuration().await;
    assert_eq!(stored["version"], 5);
    // By name.
    let expected = json!({
        "id": id,
        "name": "Afeitado",
        "active": true,
        "duration_minutes": 45,
        "buffer_minutes": 10,
        "price": { "amount_minor": 1250, "currency": "EUR" },
    });
    assert_eq!(stored["services"][0], expected);

    let mut body = service_body();
    body["name"] = json!("  Barba ");
    body["active"] = json!(false);
    body["duration_minutes"] = json!(720);
    body["buffer_minutes"] = json!(240);
    body["price"]["amount_minor"] = json!(10_000_000);
    let path = format!("services/{id}");
    let changed = desk.change(Method::PUT, &path, Some(body)).await.ok(200);
    assert_eq!(changed, json!({ "version": 6 }));
    let stored = desk.configuration().await;
    let mut expected = expected;
    expected["name"] = json!("Barba");
    expected["active"] = json!(false);
    expected["duration_minutes"] = json!(720);
    expected["buffer_minutes"] = json!(240);
    expected["price"]["amount_minor"] = json!(10_000_000);
    // Still here for the panel, gone for the customers.
    assert_eq!(stored["services"][0], expected);
    let public = desk.public("").await;
    assert_eq!(public["services"].as_array().expect("services").len(), 1);
}

pub(super) async fn professionals_are_added_replaced_and_deactivated<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store).await;
    let service = desk.service();
    let added = desk
        .change(Method::POST, "staff", Some(staff_body(&[service])))
        .await;
    let added = added.ok(201);
    let id = added["id"].as_str().expect("id").to_owned();
    let find = |configuration: &Value| {
        let staff = configuration["staff"].as_array().expect("staff");
        let found = staff.iter().find(|member| member["id"] == *id);
        found.expect("member").clone()
    };
    let mut expected = staff_body(&[service]);
    expected["id"] = json!(id);
    assert_eq!(find(&desk.configuration().await), expected);
    // Monday from 09:00 to 14:00, every five minutes, half an hour long.
    let only = format!("&staff_id={id}");
    assert_eq!(desk.starts("2030-03-04", &only).await, 55);

    let mut body = staff_body(&[]);
    body["name"] = json!("Eva");
    body["shifts"] = json!([
        { "weekday": "sunday", "start": "00:00", "end": "23:59" },
        { "weekday": "monday", "start": "16:30", "end": "20:15" },
        { "weekday": "monday", "start": "09:00", "end": "14:00" },
    ]);
    body["active"] = json!(false);
    let path = format!("staff/{id}");
    desk.change(Method::PUT, &path, Some(body.clone()))
        .await
        .ok(200);
    let mut expected = body;
    expected["id"] = json!(id);
    // Monday first, and each day in order.
    expected["shifts"].as_array_mut().expect("shifts").reverse();
    assert_eq!(find(&desk.configuration().await), expected);
    let public = desk.public("").await;
    assert_eq!(public["staff"].as_array().expect("staff").len(), 1);
}

pub(super) async fn the_hours_are_replaced_as_a_whole<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store).await;
    let hours = json!([
        { "weekday": "monday", "start": "09:00", "end": "10:00" },
        { "weekday": "monday", "start": "10:00", "end": "11:00" },
        { "weekday": "saturday", "start": "10:00", "end": "14:00" },
    ]);
    let body = json!({ "opening_hours": hours });
    desk.change(Method::PUT, "hours", Some(body)).await.ok(200);
    let stored = desk.configuration().await;
    assert_eq!(stored["opening_hours"], hours);
    assert_eq!(desk.starts("2030-03-04", "").await, 19);
    assert_eq!(desk.starts("2030-03-05", "").await, 0, "closed on Tuesday");

    let closed = json!({ "opening_hours": [] });
    desk.change(Method::PUT, "hours", Some(closed))
        .await
        .ok(200);
    assert_eq!(desk.configuration().await["opening_hours"], json!([]));
}

pub(super) async fn a_change_needs_the_version_it_is_based_on<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store.clone()).await;
    let day_off = new_holiday(&mut desk).await;
    let before = configuration(&store, desk.tenant()).await;
    let current = before.version;
    let (older, newer) = (current - 1, current + 1);
    for (method, path, body) in changes(&desk, &day_off) {
        let context = format!("{method} {path}");
        for (version, expected) in [
            (format!("\"{older}\""), (412, "configuration_changed")),
            (format!("\"{newer}\""), (412, "configuration_changed")),
            ("*".to_owned(), (400, "invalid_version")),
            (current.to_string(), (400, "invalid_version")),
            (format!("W/\"{current}\""), (400, "invalid_version")),
            (
                format!("\"{current}\", \"{newer}\""),
                (400, "invalid_version"),
            ),
            (format!("\"+{current}\""), (400, "invalid_version")),
            ("\"\"".to_owned(), (400, "invalid_version")),
            ("\"".to_owned(), (400, "invalid_version")),
            (
                "\"99999999999999999999\"".to_owned(),
                (400, "invalid_version"),
            ),
        ] {
            let refused = desk.try_change(&version, method.clone(), &path, body.clone());
            assert_eq!(refused.await.code(), expected, "{context} {version}");
        }
        let full = format!("businesses/{}/{path}", desk.slug);
        let missing = desk.browser.send(method.clone(), &full, body.clone()).await;
        assert_eq!(missing.code(), (428, "version_required"), "{context}");
        let twice = format!("\"{current}\"");
        let twice = [("if-match", &*twice), ("if-match", &*twice)];
        let twice = desk.browser.send_with(method, &full, &twice, body).await;
        assert_eq!(twice.code(), (400, "invalid_version"), "{context}");
    }
    assert_eq!(configuration(&store, desk.tenant()).await, before);
}

/// Two people, or one who presses twice: the second one finds out.
pub(super) async fn of_two_simultaneous_changes_exactly_one_wins<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store.clone()).await;
    let version = desk.version().await;
    let path = format!("businesses/{}/services", desk.slug);
    let tasks: Vec<_> = (0..6)
        .map(|_| {
            let (mut browser, version, path) =
                (desk.browser.clone(), version.clone(), path.clone());
            tokio::spawn(async move {
                let headers = [("if-match", &*version)];
                let body = Some(service_body());
                browser.send_with(Method::POST, &path, &headers, body).await
            })
        })
        .collect();
    let mut created = 0;
    for task in tasks {
        let reply = task.await.expect("task");
        if reply.status.as_u16() == 201 {
            created += 1;
        } else {
            assert_eq!(reply.code(), (412, "configuration_changed"));
        }
    }
    assert_eq!(created, 1);
    let stored = configuration(&store, desk.tenant()).await;
    assert_eq!(stored.business.services.len(), 2);
    // Repeating the same request later changes nothing either.
    let again = desk.try_change(&version, Method::POST, "services", Some(service_body()));
    assert_eq!(again.await.code(), (412, "configuration_changed"));
}

pub(super) async fn invalid_changes_are_refused_with_their_reason<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store.clone()).await;
    let before = configuration(&store, desk.tenant()).await;
    let with = |mut body: Value, pointer: &str, value: Value| {
        let (parent, field) = pointer.rsplit_once('/').expect("pointer");
        body.pointer_mut(parent).expect("parent")[field] = value;
        body
    };
    let service = |pointer: &str, value| ("services", with(service_body(), pointer, value));
    let staff = |pointer: &str, value| ("staff", with(staff_body(&[]), pointer, value));
    let interval =
        |start: &str, end: &str| json!({ "weekday": "monday", "start": start, "end": end });
    let hours = |list: Value| ("hours", json!({ "opening_hours": list }));
    let many: Vec<_> = (8..15)
        .map(|hour| interval(&format!("{hour:02}:00"), &format!("{hour:02}:30")))
        .collect();
    let (bad, name) = ("invalid_request", "invalid_display_name");
    let (out, schedule) = ("invalid_service", "invalid_schedule");
    for ((path, body), expected) in [
        (service("/name", json!(" ")), name),
        (service("/name", json!("x".repeat(101))), name),
        (service("/name", json!("a\u{7}b")), name),
        (service("/duration_minutes", json!(0)), out),
        (service("/duration_minutes", json!(721)), out),
        (service("/duration_minutes", json!(u32::MAX)), out),
        (service("/duration_minutes", json!(-5)), bad),
        (service("/duration_minutes", json!(1.5)), bad),
        (service("/buffer_minutes", json!(241)), out),
        (service("/price/amount_minor", json!(10_000_001)), out),
        (service("/price/amount_minor", json!(-1)), bad),
        // The currency is that of the business.
        (service("/price/currency", json!("EUR")), bad),
        (service("/id", json!(Uuid::new_v4())), bad),
        (("services", json!({ "name": "Barba" })), bad),
        (staff("/name", json!("")), name),
        (staff("/service_ids", json!(["x"])), bad),
        (staff("/shifts", json!(many)), schedule),
        (staff("/role", json!("owner")), bad),
        (("staff", json!({ "name": "Luis" })), bad),
        (hours(json!(many)), schedule),
        (hours(json!([interval("09:00", "09:00")])), schedule),
        (hours(json!([interval("14:00", "09:00")])), schedule),
        (
            hours(json!([
                interval("09:00", "14:00"),
                interval("13:59", "15:00")
            ])),
            schedule,
        ),
        (hours(json!([interval("09:00", "24:00")])), bad),
        (hours(json!([interval("9:00", "14:00")])), bad),
        (hours(json!([interval("09:00:00", "14:00")])), bad),
        (hours(json!([interval("+9:00", "14:00")])), bad),
        (hours(json!([interval("0900", "14:00")])), bad),
        (
            hours(json!([{ "weekday": 1, "start": "09:00", "end": "14:00" }])),
            bad,
        ),
        (
            hours(json!([{ "weekday": "Monday", "start": "09:00", "end": "14:00" }])),
            bad,
        ),
        (("hours", json!({})), bad),
    ] {
        let method = if path == "hours" {
            Method::PUT
        } else {
            Method::POST
        };
        let refused = desk.change(method, path, Some(body.clone())).await;
        assert_eq!(refused.code(), (422, expected), "{path} {body}");
    }
    assert_eq!(configuration(&store, desk.tenant()).await, before);
}

/// The most the limits allow fits in the body, and in the business.
pub(super) async fn the_largest_professional_fits<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store.clone()).await;
    let mut services = vec![desk.service()];
    for _ in 1..Collection::Services.max() {
        let service = haircut();
        services.push(service.id.as_uuid());
        store
            .save_service(desk.tenant(), service)
            .await
            .expect("save");
    }
    let one_more = desk
        .change(Method::POST, "services", Some(service_body()))
        .await;
    assert_eq!(one_more.code(), (409, "limit_reached"));

    let mut shifts = Vec::new();
    for weekday in [
        "monday",
        "tuesday",
        "wednesday",
        "thursday",
        "friday",
        "saturday",
        "sunday",
    ] {
        for hour in 10..16 {
            let (start, end) = (format!("{hour}:00"), format!("{hour}:30"));
            shifts.push(json!({ "weekday": weekday, "start": start, "end": end }));
        }
    }
    let mut body = staff_body(&services);
    body["name"] = json!("ñ".repeat(100));
    body["shifts"] = json!(shifts);
    let added = desk.change(Method::POST, "staff", Some(body)).await;
    added.ok(201);
}
