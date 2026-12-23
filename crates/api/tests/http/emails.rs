//! Which emails each command leaves in the job queue.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use jiff::SignedDuration;
use serde_json::json;
use tempro_api::BusinessStore;
use tempro_core::{EmailPreferences, ReminderLead};
use uuid::Uuid;

use super::common::support::Store;
use super::common::support::business::{all_emails, business};
use super::common::support::jobs::StoredJob;
use super::common::{Api, Counter, OTHER_PHONE, PHONE, router_with_emails};

const NOON: &str = "2030-03-04T12:00:00+00:00";
const THREE: &str = "2030-03-04T15:00:00+00:00";

/// Two servers on one database never draw the same identifiers.
static DRAWN: AtomicU64 = AtomicU64::new(0);

async fn api<S: Store + BusinessStore>(store: S) -> Api {
    let business = business(&store, 1).await;
    let first = DRAWN.fetch_add(1_000, Ordering::Relaxed);
    let (router, clock) = router_with_emails(store, Arc::new(Counter(AtomicU64::new(first))));
    Api {
        router,
        clock,
        business,
    }
}

async fn queued<S: Store>(store: &S, api: &Api) -> Vec<StoredJob> {
    store.stored_jobs(api.business.fixture.tenant).await
}

/// Kind and time of each job, sorted.
fn plan(jobs: &[StoredJob]) -> Vec<(&str, i64)> {
    let mut plan: Vec<_> = jobs.iter().map(|j| (j.kind.as_str(), j.run_at)).collect();
    plan.sort_unstable();
    plan
}

fn day_before(start: &str) -> i64 {
    let start: jiff::Timestamp = start.parse().expect("timestamp");
    (start - SignedDuration::from_hours(24)).as_second()
}

pub(super) async fn every_change_leaves_its_emails_in_the_queue<S>(store: S)
where
    S: Store + BusinessStore,
{
    let api = api(store.clone()).await;
    let monday: jiff::Timestamp = "2030-03-01T08:00:00Z".parse().expect("timestamp");
    api.clock.set(monday);
    let now = monday.as_second();
    let (booking, token) = api.booked(PHONE, NOON).await;
    let mut expected = vec![
        ("booking.confirmation", now),
        ("booking.reminder", day_before(NOON)),
    ];
    assert_eq!(plan(&queued(&store, &api).await), expected);

    api.reschedule(&token, THREE).await.ok(200);
    expected.push(("booking.reminder", day_before(THREE)));
    expected.push(("booking.rescheduled", now));
    assert_eq!(plan(&queued(&store, &api).await), expected);

    // Again: it is cancelled already, so there is no news.
    for _ in 0..2 {
        api.cancel(&token).await.ok(200);
        let jobs = queued(&store, &api).await;
        let mut expected = expected.clone();
        expected.insert(0, ("booking.cancelled", now));
        assert_eq!(plan(&jobs), expected);
        // Only the identifier of the booking, nothing about the customer.
        for job in jobs {
            let payload: serde_json::Value = serde_json::from_str(&job.payload).expect("JSON");
            assert_eq!(payload, json!({ "booking_id": booking["id"] }));
        }
    }
}

pub(super) async fn without_an_address_or_a_mail_server_nothing_is_queued<S>(store: S)
where
    S: Store + BusinessStore,
{
    let with_server = api(store.clone()).await;
    let mut body = with_server.booking(PHONE, NOON);
    body["customer"]["email"] = json!(null);
    let booked = with_server.book(&body).await.ok(201);
    let without_server = Api::new(store.clone(), 1).await;
    let (_, token) = without_server.booked(PHONE, NOON).await;
    let anonymous = booked["manage_token"].as_str().expect("token").to_owned();
    for (api, token) in [(with_server, anonymous), (without_server, token)] {
        api.reschedule(&token, THREE).await.ok(200);
        api.cancel(&token).await.ok(200);
        assert_eq!(queued(&store, &api).await, []);
    }
}

pub(super) async fn a_repeated_request_queues_nothing_more<S>(store: S)
where
    S: Store + BusinessStore,
{
    let api = api(store.clone()).await;
    let body = api.booking(PHONE, NOON);
    let key = Some(Uuid::new_v4());
    let first = api.post("/bookings", None, key, Some(&body)).await.ok(201);
    let before = queued(&store, &api).await;
    assert!(!before.is_empty());
    api.post("/bookings", None, key, Some(&body)).await.ok(201);
    assert_eq!(queued(&store, &api).await, before);
    // Nor does one that fails.
    let conflict = api.book(&api.booking(OTHER_PHONE, NOON)).await;
    assert_eq!(conflict.status, 409);
    assert_eq!(queued(&store, &api).await, before);

    let token = first["manage_token"].as_str().expect("token");
    let to = json!({ "start": THREE });
    let key = Some(Uuid::new_v4());
    let path = "/booking/reschedule";
    api.post(path, Some(token), key, Some(&to)).await.ok(200);
    let before = queued(&store, &api).await;
    api.post(path, Some(token), key, Some(&to)).await.ok(200);
    assert_eq!(queued(&store, &api).await, before);
}

pub(super) async fn a_close_appointment_has_no_reminder<S>(store: S)
where
    S: Store + BusinessStore,
{
    let api = api(store.clone()).await;
    let due: jiff::Timestamp = "2030-03-03T12:00:00Z".parse().expect("timestamp");
    api.clock.set(due);
    let (_, token) = api.booked(PHONE, NOON).await;
    let kinds =
        |jobs: Vec<StoredJob>| -> Vec<String> { jobs.into_iter().map(|job| job.kind).collect() };
    let jobs = kinds(queued(&store, &api).await);
    assert_eq!(jobs, ["booking.confirmation"]);
    // Three hours later is far enough again.
    api.reschedule(&token, THREE).await.ok(200);
    let mut jobs = kinds(queued(&store, &api).await);
    jobs.sort_unstable();
    let expected = [
        "booking.confirmation",
        "booking.reminder",
        "booking.rescheduled",
    ];
    assert_eq!(jobs, expected);
}

/// A business decides which emails its customers get, and when.
pub(super) async fn only_the_emails_of_the_business_are_queued<S>(store: S)
where
    S: Store + BusinessStore,
{
    let off = EmailPreferences::default();
    let lead = ReminderLead::new(3).expect("lead");
    let cases = [
        (off, vec![]),
        (
            EmailPreferences {
                confirmation: true,
                ..off
            },
            vec!["booking.confirmation"],
        ),
        (
            EmailPreferences {
                rescheduled: true,
                ..off
            },
            vec!["booking.rescheduled"],
        ),
        (
            EmailPreferences {
                cancelled: true,
                ..off
            },
            vec!["booking.cancelled"],
        ),
        (
            EmailPreferences {
                reminder: Some(lead),
                ..off
            },
            vec!["booking.reminder", "booking.reminder"],
        ),
    ];
    for (emails, expected) in cases {
        let api = api(store.clone()).await;
        api.business.choose(&store, emails).await;
        let (_, token) = api.booked(PHONE, NOON).await;
        api.reschedule(&token, THREE).await.ok(200);
        api.cancel(&token).await.ok(200);
        let jobs = queued(&store, &api).await;
        let plan = plan(&jobs);
        let kinds: Vec<_> = plan.iter().map(|(kind, _)| *kind).collect();
        assert_eq!(kinds, expected, "{emails:?}");
        if emails.reminder.is_some() {
            let due = |start| day_before(start) + 21 * 3600;
            let times: Vec<_> = plan.iter().map(|(_, due)| *due).collect();
            assert_eq!(times, [due(NOON), due(THREE)]);
        }
    }

    // Turned on later: from the next change on.
    let api = api(store.clone()).await;
    api.business.choose(&store, off).await;
    let (_, token) = api.booked(PHONE, NOON).await;
    api.business.choose(&store, all_emails(24)).await;
    assert_eq!(queued(&store, &api).await, []);
    api.cancel(&token).await.ok(200);
    let jobs = queued(&store, &api).await;
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].kind, "booking.cancelled");
}
