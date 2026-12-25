//! Changing the settings from the panel. That nobody else gets in, and what a
//! version is for, is tested for every endpoint in `configuration` and
//! `configuration_access`.

use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use axum::http::Method;
use serde_json::{Value, json};
use tempro_api::{BusinessStore, PanelStore};
use tempro_core::{BookingPolicy, BufferPolicy, CustomerPolicy};

use super::common::support::business::configuration;
use super::common::support::team::{ADMIN, PROFESSIONAL};
use super::common::support::{Store, mins};
use super::common::{Api, Counter, OTHER_PHONE, PHONE, panel_router, router_with_emails};
use super::configuration::{Desk, settings_body};

const MONDAY: &str = "2030-03-04";
const NOON: &str = "2030-03-04T12:00:00+00:00";

fn with(mut body: Value, pointer: &str, value: Value) -> Value {
    *body.pointer_mut(pointer).expect("field") = value;
    body
}

fn emails(
    confirmation: bool,
    rescheduled: bool,
    cancelled: bool,
    reminder: impl Into<Value>,
) -> Value {
    json!({
        "confirmation": confirmation,
        "rescheduled": rescheduled,
        "cancelled": cancelled,
        "reminder_hours": reminder.into(),
    })
}

impl<S: Store + BusinessStore + PanelStore> Desk<S> {
    async fn save(&mut self, settings: Value) {
        let saved = self.change(Method::PUT, "settings", Some(settings)).await;
        saved.ok(200);
    }

    /// The settings as they are, to change something in them.
    async fn settings(&mut self) -> Value {
        self.configuration().await["settings"].take()
    }
}

pub(super) async fn the_settings_are_replaced_as_a_whole<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store).await;
    let mut before = desk.configuration().await;
    let first = before["settings"].clone();
    let changed = desk.change(Method::PUT, "settings", Some(settings_body()));
    assert_eq!(changed.await.ok(200), json!({ "version": 5 }));
    let after = desk.configuration().await;
    before["version"] = json!(5);
    before["settings"] = settings_body();
    assert_eq!(after, before, "nothing else changed");
    let public = desk.public("").await;
    assert_eq!(public["name"], "Barbería Ñandú");
    assert_eq!(public["locale"], "en-GB");

    // No email at all is as good a choice, and so are the outermost values.
    let least = json!({
        "name": "X",
        "locale": "es",
        "slot_step_minutes": 5,
        "buffer_policy": "may_exceed_closing",
        "min_advance_minutes": 0,
        "max_advance_minutes": 0,
        "min_notice_minutes": 0,
        "max_active_per_phone": 1,
        "emails": emails(false, false, false, Value::Null),
    });
    let most = json!({
        "name": "ñ".repeat(100),
        "locale": "ast",
        "slot_step_minutes": 240,
        "buffer_policy": "within_working_hours",
        "min_advance_minutes": 527_040,
        "max_advance_minutes": 527_040,
        "min_notice_minutes": 527_040,
        "max_active_per_phone": 50,
        "emails": emails(true, true, true, 168),
    });
    // What was read can be sent back.
    for body in [least, most, first] {
        desk.save(body.clone()).await;
        assert_eq!(desk.settings().await, body);
    }
}

pub(super) async fn an_admin_changes_the_settings_and_a_professional_does_not<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store).await;
    let admin = desk.hire(ADMIN, "admin").await;
    desk.hire(PROFESSIONAL, "professional").await;
    let (mut by_admin, mut by_professional) =
        (desk.seat(ADMIN).await, desk.seat(PROFESSIONAL).await);
    let body = || Some(settings_body());
    let put = Method::PUT;
    let saved = desk.change_as(&mut by_admin, put.clone(), "settings", body());
    saved.await.ok(200);
    let refused = desk.change_as(&mut by_professional, put.clone(), "settings", body());
    assert_eq!(refused.await.code(), (403, "forbidden"));
    let path = format!("members/{admin}");
    desk.change(Method::DELETE, &path, None).await.ok(200);
    let refused = desk.change_as(&mut by_admin, put, "settings", body());
    assert_eq!(refused.await.code(), (404, "business_not_found"));
}

/// Forgetting one must not turn an email on or off, or anything else.
pub(super) async fn every_setting_has_to_be_there<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store.clone()).await;
    let before = configuration(&store, desk.tenant()).await;
    let mut tried = 0;
    for parent in ["", "/emails"] {
        let body = settings_body();
        let fields = body.pointer(parent).expect("parent").as_object();
        for field in fields.expect("fields").keys() {
            let mut body = settings_body();
            let fields = body.pointer_mut(parent).expect("parent").as_object_mut();
            fields.expect("fields").remove(field);
            let refused = desk.change(Method::PUT, "settings", Some(body)).await;
            assert_eq!(refused.code(), (422, "invalid_request"), "{parent}/{field}");
            tried += 1;
        }
    }
    assert_eq!(tried, 13);
    assert_eq!(configuration(&store, desk.tenant()).await, before);
}

pub(super) async fn invalid_settings_are_refused_with_their_reason<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store.clone()).await;
    let before = configuration(&store, desk.tenant()).await;
    let (bad, name, locale) = ("invalid_request", "invalid_display_name", "invalid_locale");
    let (booking, customer) = ("invalid_booking_policy", "invalid_customer_policy");
    let reminder = "invalid_reminder";
    for (pointer, value, expected) in [
        ("/name", json!(" "), name),
        ("/name", json!("x".repeat(101)), name),
        ("/name", json!(null), bad),
        ("/locale", json!("es_ES"), locale),
        ("/locale", json!(""), locale),
        ("/slot_step_minutes", json!(0), booking),
        ("/slot_step_minutes", json!(4), booking),
        ("/slot_step_minutes", json!(241), booking),
        ("/slot_step_minutes", json!(-5), bad),
        ("/slot_step_minutes", json!(7.5), bad),
        ("/buffer_policy", json!("Within_Working_Hours"), bad),
        ("/buffer_policy", json!(null), bad),
        // Longer than the maximum.
        ("/min_advance_minutes", json!(64_801), booking),
        ("/max_advance_minutes", json!(89), booking),
        ("/max_advance_minutes", json!(527_041), booking),
        ("/max_advance_minutes", json!(u32::MAX), booking),
        ("/min_notice_minutes", json!(527_041), customer),
        ("/min_notice_minutes", json!(-1), bad),
        ("/max_active_per_phone", json!(0), customer),
        ("/max_active_per_phone", json!(51), customer),
        ("/emails", json!(null), bad),
        ("/emails/confirmation", json!(null), bad),
        ("/emails/confirmation", json!("yes"), bad),
        ("/emails/reminder_hours", json!(0), reminder),
        ("/emails/reminder_hours", json!(169), reminder),
        ("/emails/reminder_hours", json!(257), reminder),
        ("/emails/reminder_hours", json!(1.5), bad),
        ("/emails/reminder_hours", json!(false), bad),
    ] {
        let body = with(settings_body(), pointer, value);
        let refused = desk.change(Method::PUT, "settings", Some(body.clone()));
        assert_eq!(refused.await.code(), (422, expected), "{body}");
    }
    // Neither what is only read nor what does not exist.
    for (field, value) in [
        ("slug", json!(desk.slug)),
        ("time_zone", json!("UTC")),
        ("currency", json!("EUR")),
        ("emails_available", json!(true)),
        ("opening_hours", json!([])),
        ("surprise", json!(1)),
    ] {
        let mut body = settings_body();
        body[field] = value;
        let refused = desk.change(Method::PUT, "settings", Some(body)).await;
        assert_eq!(refused.code(), (422, bad), "{field}");
    }
    let mut body = settings_body();
    body["emails"]["surprise"] = json!(true);
    let refused = desk.change(Method::PUT, "settings", Some(body)).await;
    assert_eq!(refused.code(), (422, bad));
    assert_eq!(configuration(&store, desk.tenant()).await, before);
}

/// Stored by the operator: it is shown as it is.
pub(super) async fn settings_beyond_the_limits_are_shown<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store.clone()).await;
    let mut settings = desk.panel.business.settings.clone();
    let (step, years) = (mins(1), mins(5_270_400));
    let policy = BookingPolicy::new(step, mins(0), years, BufferPolicy::MayExceedClosing);
    settings.booking_policy = policy.expect("policy");
    settings.customer_policy = CustomerPolicy::new(years, 1_000).expect("policy");
    let saved = store.save_settings(desk.tenant(), settings).await;
    saved.expect("save");
    let shown = desk.settings().await;
    assert_eq!(shown["slot_step_minutes"], 1);
    assert_eq!(shown["max_advance_minutes"], 5_270_400);
    assert_eq!(shown["min_notice_minutes"], 5_270_400);
    assert_eq!(shown["max_active_per_phone"], 1_000);
    let refused = desk.change(Method::PUT, "settings", Some(shown)).await;
    assert_eq!(refused.code(), (422, "invalid_booking_policy"));
}

pub(super) async fn customers_book_by_the_new_policies_at_once<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store).await;
    let api = Api {
        router: desk.panel.router.clone(),
        clock: desk.panel.clock.clone(),
        business: desk.panel.business.clone(),
    };
    let settings = desk.settings().await;
    // From 08:00 to 20:00, half an hour long.
    assert_eq!(desk.starts(MONDAY, "").await, 139);
    let hourly = with(settings.clone(), "/slot_step_minutes", json!(60));
    desk.save(hourly.clone()).await;
    assert_eq!(desk.starts(MONDAY, "").await, 12);
    let off_grid = api.booking(PHONE, "2030-03-04T12:05:00+00:00");
    let off_grid = api.book(&off_grid).await;
    assert_eq!(off_grid.code(), (409, "slot_unavailable"));

    let one = with(hourly, "/max_active_per_phone", json!(1));
    desk.save(one.clone()).await;
    let (_, token) = api.booked(PHONE, NOON).await;
    let second = api.booking(PHONE, "2030-03-04T15:00:00+00:00");
    let second = api.book(&second).await;
    assert_eq!(second.code(), (409, "too_many_active_bookings"));

    // Nobody may cancel any more, and nobody may book.
    let strict = with(one, "/min_notice_minutes", json!(527_040));
    let strict = with(strict, "/max_advance_minutes", json!(0));
    desk.save(strict).await;
    assert_eq!(api.cancel(&token).await.code(), (409, "notice_too_short"));
    let far = api.book(&api.booking(OTHER_PHONE, NOON)).await;
    assert_eq!(far.code(), (422, "outside_booking_window"));
    assert_eq!(desk.starts(MONDAY, "").await, 0);
    // The one that was there stays.
    desk.save(settings).await;
    api.cancel(&token).await.ok(200);
}

pub(super) async fn the_emails_are_those_the_panel_chose<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store.clone()).await;
    let entropy = Arc::new(Counter(AtomicU64::new(1 << 40)));
    let (router, clock) = router_with_emails(store.clone(), entropy);
    let api = Api {
        router,
        clock,
        business: desk.panel.business.clone(),
    };
    let settings = desk.settings().await;
    let queued = async || {
        let jobs = store.stored_jobs(api.business.fixture.tenant).await;
        let kinds = jobs.into_iter().map(|job| job.kind);
        let mut kinds: Vec<_> = kinds.filter(|kind| kind.starts_with("booking.")).collect();
        kinds.sort_unstable();
        kinds
    };
    let none = emails(false, false, false, Value::Null);
    let mut expected: Vec<&str> = Vec::new();
    for (chosen, more) in [
        (none, vec![]),
        (
            emails(true, false, false, Value::Null),
            vec!["booking.confirmation"],
        ),
        (
            emails(false, true, false, Value::Null),
            vec!["booking.rescheduled"],
        ),
        (
            emails(false, false, true, Value::Null),
            vec!["booking.cancelled"],
        ),
        // Of the first start and of the one it moves to.
        (
            emails(false, false, false, 1),
            vec!["booking.reminder", "booking.reminder"],
        ),
    ] {
        let context = chosen.to_string();
        desk.save(with(settings.clone(), "/emails", chosen.clone()))
            .await;
        assert_eq!(desk.settings().await["emails"], chosen);
        let (_, token) = api.booked(PHONE, NOON).await;
        api.reschedule(&token, "2030-03-04T15:00:00+00:00")
            .await
            .ok(200);
        api.cancel(&token).await.ok(200);
        expected.extend(more);
        expected.sort_unstable();
        assert_eq!(queued().await, expected, "{context}");
    }
}

/// The choice is for when there is a mail server.
pub(super) async fn a_server_that_sends_nothing_says_so_and_keeps_the_choice<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store.clone()).await;
    assert_eq!(desk.configuration().await["emails_available"], true);
    // The session is from before the mail server was removed.
    (desk.browser.router, _) = panel_router(store, false, |panel| panel);
    desk.save(settings_body()).await;
    let found = desk.configuration().await;
    assert_eq!(found["emails_available"], false);
    assert_eq!(found["settings"], settings_body());
}
