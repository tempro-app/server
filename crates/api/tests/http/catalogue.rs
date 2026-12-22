//! The public profile and the openings.

use jiff::civil::{Weekday, time};
use serde_json::{Value, json};
use tempro_api::BusinessStore;
use tempro_core::{BookingPolicy, BufferPolicy, BusinessTimeZone, DailyInterval, WeeklySchedule};
use uuid::Uuid;

use super::common::support::business::{haircut, professional};
use super::common::support::{Store, add_staff, mins};
use super::common::{Api, PHONE};

pub(super) async fn the_profile_lists_only_what_is_active_and_public<S: Store + BusinessStore>(
    store: S,
) {
    let api = Api::new(store.clone(), 2).await;
    let f = &api.business.fixture;
    let mut retired = haircut();
    retired.active = false;
    store
        .save_service(f.tenant, retired.clone())
        .await
        .expect("service");
    let kept = api.business.service.id;
    let mut left = professional(f.id(0), "Left", &[kept]);
    left.active = false;
    store
        .save_professional(f.tenant, left)
        .await
        .expect("professional");
    let both = professional(f.id(1), "Marta", &[kept, retired.id]);
    store
        .save_professional(f.tenant, both)
        .await
        .expect("professional");
    // Without a name: not public yet.
    add_staff(&store, f.tenant).await;

    let service = kept.as_uuid();
    assert_eq!(
        api.get("").await.ok(200),
        json!({
            "slug": api.business.settings.slug.as_str(),
            "name": "Test barber",
            "time_zone": "UTC",
            "currency": "EUR",
            "locale": "es-ES",
            "services": [{
                "id": service,
                "name": "Haircut",
                "duration_minutes": 30,
                "price": { "amount_minor": 1500, "currency": "EUR" },
            }],
            "staff": [{ "id": f.id(1).as_uuid(), "name": "Marta", "service_ids": [service] }],
        })
    );
}

fn starts(body: &Value, day: usize) -> Vec<&str> {
    let starts = body["days"][day]["starts"].as_array().expect("starts");
    starts.iter().map(|s| s.as_str().expect("text")).collect()
}

pub(super) async fn openings_are_grouped_by_date_and_follow_the_agenda<S>(store: S)
where
    S: Store + BusinessStore,
{
    let api = Api::new(store, 1).await;
    let body = api.availability("&from=2030-03-04&days=2").await.ok(200);
    assert_eq!(body["days"].as_array().expect("days").len(), 2);
    assert_eq!(body["days"][0]["date"], "2030-03-04");
    assert_eq!(body["days"][1]["date"], "2030-03-05");
    assert_eq!(body["staff_id"], Value::Null);
    let first = starts(&body, 0);
    // 08:00 to 19:30 every five minutes.
    assert_eq!(first.len(), 139);
    assert_eq!(first[0], "2030-03-04T08:00:00+00:00");
    assert_eq!(first[138], "2030-03-04T19:30:00+00:00");

    api.booked(PHONE, "2030-03-04T09:00:00Z").await;
    let body = api.availability("&from=2030-03-04&days=1").await.ok(200);
    let open = starts(&body, 0);
    // Everything overlapping 09:00-09:30 is gone, what touches it is not.
    assert_eq!(open.len(), 139 - 11);
    assert!(open.contains(&"2030-03-04T08:30:00+00:00"));
    assert!(!open.contains(&"2030-03-04T08:35:00+00:00"));
    assert!(!open.contains(&"2030-03-04T09:25:00+00:00"));
    assert!(open.contains(&"2030-03-04T09:30:00+00:00"));

    // A week by default, past dates are listed without starts.
    let body = api.availability("&from=2030-02-27").await.ok(200);
    assert_eq!(body["days"].as_array().expect("days").len(), 7);
    assert!(starts(&body, 0).is_empty());
}

pub(super) async fn openings_can_be_limited_to_one_professional<S>(store: S)
where
    S: Store + BusinessStore,
{
    let api = Api::new(store, 2).await;
    let nine = "2030-03-04T09:00:00+00:00";
    let (booking, _) = api.booked(PHONE, nine).await;
    let busy = booking["staff"]["id"].as_str().expect("id");
    for member in &api.business.fixture.staff {
        let id = member.staff.as_uuid();
        let query = format!("&from=2030-03-04&days=1&staff_id={id}");
        let body = api.availability(&query).await.ok(200);
        assert_eq!(body["staff_id"], id.to_string());
        assert_eq!(starts(&body, 0).contains(&nine), id.to_string() != busy);
    }
    let anyone = api.availability("&from=2030-03-04&days=1").await.ok(200);
    assert!(starts(&anyone, 0).contains(&nine));
}

/// Madrid: 2030-03-31 has no 02:00-03:00; 2030-10-27 has it twice.
pub(super) async fn openings_follow_the_clock_changes<S: Store + BusinessStore>(store: S) {
    let mut api = Api::new(store.clone(), 1).await;
    let mut nights = WeeklySchedule::new();
    let interval = DailyInterval::new(time(1, 0, 0, 0), time(4, 0, 0, 0)).expect("interval");
    nights
        .add_interval(Weekday::Sunday, interval)
        .expect("added");
    let settings = &mut api.business.settings;
    settings.time_zone = BusinessTimeZone::new("Europe/Madrid").expect("zone");
    settings.opening_hours = nights.clone();
    settings.booking_policy = BookingPolicy::new(
        mins(30),
        mins(0),
        mins(60 * 24 * 365),
        BufferPolicy::MayExceedClosing,
    )
    .expect("policy");
    let f = &api.business.fixture;
    let mut member = professional(f.id(0), "Marta", &[api.business.service.id]);
    member.shifts = nights;
    store
        .save_settings(f.tenant, api.business.settings.clone())
        .await
        .expect("settings");
    store
        .save_professional(f.tenant, member)
        .await
        .expect("professional");

    let spring = api.availability("&from=2030-03-31&days=1").await.ok(200);
    assert_eq!(
        starts(&spring, 0),
        [
            "2030-03-31T01:00:00+01:00",
            "2030-03-31T01:30:00+01:00",
            "2030-03-31T03:00:00+02:00",
            "2030-03-31T03:30:00+02:00",
        ]
    );
    let autumn = api.availability("&from=2030-10-27&days=1").await.ok(200);
    let open = starts(&autumn, 0);
    assert_eq!(
        open,
        [
            "2030-10-27T01:00:00+02:00",
            "2030-10-27T01:30:00+02:00",
            "2030-10-27T02:00:00+02:00",
            "2030-10-27T02:30:00+02:00",
            "2030-10-27T02:00:00+01:00",
            "2030-10-27T02:30:00+01:00",
            "2030-10-27T03:00:00+01:00",
            "2030-10-27T03:30:00+01:00",
        ]
    );
    // The two 02:30 are different openings.
    let (booking, _) = api.booked(PHONE, open[5]).await;
    assert_eq!(booking["start"], open[5]);
    let autumn = api.availability("&from=2030-10-27&days=1").await.ok(200);
    assert!(starts(&autumn, 0).contains(&open[3]));
    assert!(!starts(&autumn, 0).contains(&open[5]));
}

pub(super) async fn unknown_businesses_services_and_staff_are_404<S>(store: S)
where
    S: Store + BusinessStore,
{
    let mut api = Api::new(store.clone(), 2).await;
    let f = api.business.fixture.clone();
    let unknown = Uuid::new_v4();
    let start = "2030-03-04T09:00:00Z";

    let reply = api
        .get(&format!(
            "/availability?service_id={unknown}&from=2030-03-04"
        ))
        .await;
    assert_eq!(reply.code(), (404, "service_not_found"));
    let mut body = api.booking(PHONE, start);
    body["service_id"] = json!(unknown);
    assert_eq!(api.book(&body).await.code(), (404, "service_not_found"));

    // Unknown, inactive and not performing the service look the same.
    let kept = api.business.service.id;
    let mut left = professional(f.id(0), "Left", &[kept]);
    left.active = false;
    store
        .save_professional(f.tenant, left)
        .await
        .expect("professional");
    store
        .save_professional(f.tenant, professional(f.id(1), "Marta", &[]))
        .await
        .expect("professional");
    for staff in [unknown, f.id(0).as_uuid(), f.id(1).as_uuid()] {
        let query = format!("&from=2030-03-04&staff_id={staff}");
        let reply = api.availability(&query).await;
        assert_eq!(reply.code(), (404, "staff_not_found"));
        let mut body = api.booking(PHONE, start);
        body["staff_id"] = json!(staff);
        assert_eq!(api.book(&body).await.code(), (404, "staff_not_found"));
    }
    // Nobody performs the service: nothing is open, nothing can be booked.
    let body = api.availability("&from=2030-03-04&days=1").await.ok(200);
    assert!(starts(&body, 0).is_empty());
    let reply = api.book(&api.booking(PHONE, start)).await;
    assert_eq!(reply.code(), (409, "slot_unavailable"));

    let mut retired = api.business.service.clone();
    retired.active = false;
    store
        .save_service(f.tenant, retired)
        .await
        .expect("service");
    let reply = api.availability("&from=2030-03-04").await;
    assert_eq!(reply.code(), (404, "service_not_found"));

    let book = api.booking(PHONE, start);
    for slug in ["nobody-here", "Not%20a%20slug", "%FF"] {
        for rest in ["", "/booking"] {
            let request = axum::http::Request::get(format!("/v1/businesses/{slug}{rest}"))
                .body(axum::body::Body::empty())
                .expect("request");
            let reply = super::common::send(&api.router, request).await;
            assert_eq!(reply.code(), (404, "business_not_found"), "{slug}{rest}");
        }
    }
    api.business.settings.slug = tempro_core::Slug::new("nobody-here").expect("slug");
    assert_eq!(api.book(&book).await.code(), (404, "business_not_found"));
}
