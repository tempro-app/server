//! Managing the demo business from the panel of the real binary, what its
//! customers see of it, and who gets in.

#![allow(clippy::expect_used, clippy::panic)]

#[path = "../../../crates/storage/tests/support/mod.rs"]
mod support;

#[path = "../../../crates/notify/tests/support/smtp_server.rs"]
mod smtp_server;

mod panel;
mod server;

use std::time::{Duration, Instant};

use jiff::civil::Date;
use jiff::{Timestamp, ToSpan as _};
use panel::{Browser, Database, OWNER, code, start};
use serde_json::{Value, json};
use server::Server;
use smtp_server::{Received, SmtpServer};

const REASON: &str = "Appendectomy";

/// Two weeks from `first` with their starts, for any professional.
fn openings(server: &Server, service: &str, first: Date) -> Vec<Value> {
    let path = format!("/availability?service_id={service}&from={first}&days=14");
    let found = server.send(("GET", &path), None, None, 200);
    found["days"].as_array().expect("days").clone()
}

fn starts(day: &Value) -> &Vec<Value> {
    day["starts"].as_array().expect("starts")
}

/// A change based on `version`.
fn change(
    browser: &mut Browser<'_>,
    version: &Value,
    (method, path): (&str, &str),
    body: Option<&Value>,
) -> (u16, Value) {
    let path = format!("businesses/demo/{path}");
    let headers = format!("If-Match: \"{version}\"\r\n");
    browser.send_with(method, &path, &headers, body)
}

async fn an_owner_manages_the_business(database: &Database) {
    let mail = SmtpServer::start(&[]).await;
    let server = start(database, &mail);
    let mut browser = Browser {
        server: &server,
        cookies: Vec::new(),
    };
    let path = "businesses/demo/configuration";
    assert_eq!(browser.send("GET", path, None).0, 401);
    let challenge = browser.ask(OWNER);
    let (_, right) = code(&mail, &server, 1).await;
    assert_eq!(browser.write(&challenge, &right).0, 200);

    // A new service, performed by a new professional.
    let (status, first) = browser.send("GET", path, None);
    assert_eq!(status, 200, "{first}");
    let shave = json!({
        "name": "Afeitado",
        "active": true,
        "duration_minutes": 20,
        "buffer_minutes": 5,
        "price": { "amount_minor": 900 },
    });
    let add = ("POST", "services");
    let (status, added) = change(&mut browser, &first["version"], add, Some(&shave));
    assert_eq!(status, 201, "{added}");
    let (status, again) = change(&mut browser, &first["version"], add, Some(&shave));
    let refused = (status, &again["error"]["code"]);
    assert_eq!(refused, (412, &json!("configuration_changed")));
    let service = added["id"].as_str().expect("id").to_owned();
    // Once: every listing has the same dates, also when midnight passes. Two days
    // ahead, so that none of them is today by then.
    let today = Timestamp::now().in_tz("Europe/Madrid").expect("zone");
    let from = today.date().saturating_add(2.days());
    let everybody: Vec<_> = openings(&server, &service, from);
    assert!(everybody.iter().all(|day| starts(day).is_empty()));
    let luis = json!({
        "name": "Leovigildo",
        "active": true,
        "service_ids": [service],
        "shifts": first["opening_hours"],
    });
    let add = ("POST", "staff");
    let (status, luis) = change(&mut browser, &added["version"], add, Some(&luis));
    assert_eq!(status, 201, "{luis}");

    // A customer books, and then he takes that day off.
    let days = openings(&server, &service, from);
    let open = days.iter().find(|day| !starts(day).is_empty());
    let open = open.expect("an open day in two weeks").clone();
    let booking = json!({
        "service_id": service,
        "start": starts(&open)[0],
        "customer": { "name": "Ana", "phone": "+34600111222" },
    });
    let booked = server.send(("POST", "/bookings"), None, Some(&booking), 201);
    let token = booked["manage_token"].as_str().expect("token");
    let vacation = json!({
        "staff_id": luis["id"],
        "first_day": open["date"],
        "last_day": open["date"],
        "reason": REASON,
    });
    let add = ("POST", "days-off");
    let (status, away) = change(&mut browser, &luis["version"], add, Some(&vacation));
    assert_eq!((status, &away["affected_appointments"]), (201, &json!(1)));
    let (_, stored) = browser.send("GET", path, None);
    assert_eq!(stored["days_off"][0]["reason"], REASON);
    assert_eq!(stored["version"], away["version"]);

    let closed = openings(&server, &service, from);
    for (before, after) in days.iter().zip(&closed) {
        if after["date"] == open["date"] {
            assert!(starts(after).is_empty());
        } else {
            assert_eq!(before, after);
        }
    }
    let refused = server.send(("POST", "/bookings"), None, Some(&booking), 409);
    assert_eq!(refused["error"]["code"], "slot_unavailable");
    let kept = server.send(("GET", "/booking"), Some(token), None, 200);
    assert_eq!(kept["status"], "confirmed");

    let remove = format!("days-off/{}", away["id"].as_str().expect("id"));
    let remove = ("DELETE", &*remove);
    let (status, removed) = change(&mut browser, &away["version"], remove, None);
    assert_eq!(status, 200, "{removed}");
    let after = openings(&server, &service, from);
    let after = after.iter().find(|day| day["date"] == open["date"]);
    // All but what the booking takes.
    assert!(!starts(after.expect("the same day")).is_empty());

    let logs = server.logs();
    assert!(logs.contains("the configuration of a business was changed"));
    for private in [REASON, "Leovigildo", "Afeitado"] {
        assert!(!logs.contains(private), "{private}");
    }
}

const HIRED: &str = "leo@example.com";

/// Signs in with the code of the message number `count`.
async fn sign_in(browser: &mut Browser<'_>, mail: &SmtpServer, email: &str, count: usize) {
    let challenge = browser.ask(email);
    let (to, right) = code(mail, browser.server, count).await;
    assert_eq!(to, email);
    assert_eq!(browser.write(&challenge, &right).0, 200);
}

async fn an_owner_names_and_removes_an_admin(database: &Database) {
    let mail = SmtpServer::start(&[]).await;
    let server = start(database, &mail);
    let at = || Browser {
        server: &server,
        cookies: Vec::new(),
    };
    let (mut owner, mut hired) = (at(), at());
    sign_in(&mut owner, &mail, OWNER, 1).await;
    let path = "businesses/demo/members";
    let (status, first) = owner.send("GET", path, None);
    assert_eq!(status, 200, "{first}");
    assert_eq!(first["members"][0]["email"], OWNER);
    let (_, configured) = owner.send("GET", "businesses/demo/configuration", None);

    let staff = &configured["staff"][0]["id"];
    let new = json!({ "email": HIRED, "role": "professional", "staff_id": staff });
    let add = ("POST", "members");
    let (status, added) = change(&mut owner, &first["version"], add, Some(&new));
    assert_eq!(status, 201, "{added}");
    // As themselves: a code of their own, and their own agenda only.
    sign_in(&mut hired, &mail, HIRED, 2).await;
    assert_eq!(hired.send("GET", path, None).0, 403);

    let own = format!("members/{}", added["id"].as_str().expect("id"));
    let admin = json!({ "role": "admin", "staff_id": staff });
    let promote = ("PUT", &*own);
    let (status, promoted) = change(&mut owner, &added["version"], promote, Some(&admin));
    assert_eq!(status, 200, "{promoted}");
    let (status, listed) = hired.send("GET", path, None);
    assert_eq!((status, &listed["version"]), (200, &promoted["version"]));
    let another = json!({ "email": "eva@example.com", "role": "admin", "staff_id": null });
    let (status, refused) = change(&mut hired, &promoted["version"], add, Some(&another));
    let refused = (status, &refused["error"]["code"]);
    assert_eq!(refused, (403, &json!("forbidden")));

    let remove = ("DELETE", &*own);
    let (status, removed) = change(&mut owner, &promoted["version"], remove, None);
    assert_eq!(status, 200, "{removed}");
    assert_eq!(hired.send("GET", path, None).0, 404);
    let (status, session) = hired.send("GET", "session", None);
    assert_eq!((status, &session["businesses"]), (200, &json!([])));

    let logs = server.logs();
    assert!(logs.contains("the members of a business were changed"));
    for private in [HIRED, OWNER, "eva@"] {
        assert!(!logs.contains(private), "{private}");
    }
}

/// Each message that arrives is the next one that was wanted: one too many
/// would take its place.
async fn an_owner_chooses_the_emails(database: &Database) {
    let mail = SmtpServer::start(&[]).await;
    let server = start(database, &mail);
    let mut owner = Browser {
        server: &server,
        cookies: Vec::new(),
    };
    sign_in(&mut owner, &mail, OWNER, 1).await;
    let path = "businesses/demo/configuration";
    let (status, first) = owner.send("GET", path, None);
    assert_eq!((status, &first["emails_available"]), (200, &json!(true)));
    let mut settings = first["settings"].clone();
    let mut version = first["version"].clone();
    let mut choose = |confirmation: bool, cancelled: bool| {
        settings["emails"] = json!({
            "confirmation": confirmation,
            "rescheduled": false,
            "cancelled": cancelled,
            "reminder_hours": null,
        });
        let replace = ("PUT", "settings");
        let (status, saved) = change(&mut owner, &version, replace, Some(&settings));
        assert_eq!(status, 200, "{saved}");
        version = saved["version"].clone();
    };

    let service = first["services"][0]["id"].as_str().expect("id");
    let today = Timestamp::now().in_tz("Europe/Madrid").expect("zone");
    let days = openings(&server, service, today.date().saturating_add(2.days()));
    let open = days.iter().find(|day| !starts(day).is_empty());
    let booking = json!({
        "service_id": service,
        "start": starts(open.expect("an open day in two weeks"))[0],
        "customer": { "name": "Ana", "phone": "+34600111222", "email": "ana@mail.example" },
    });
    let book = || server.send(("POST", "/bookings"), None, Some(&booking), 201);

    choose(false, false);
    let booked = book();
    choose(false, true);
    let token = booked["manage_token"].as_str().expect("token");
    server.send(("POST", "/booking/cancel"), Some(token), None, 200);
    let cancellation = arrived(&mail, &server, 2).await;
    assert_eq!(cancellation.to, "ana@mail.example");
    // The only one without a link to manage the booking.
    let link = "/b/demo/booking#";
    assert!(!cancellation.part("text/plain").contains(link));

    choose(true, false);
    book();
    let confirmation = arrived(&mail, &server, 3).await;
    assert_eq!(confirmation.to, "ana@mail.example");
    assert!(confirmation.part("text/plain").contains(link));
    assert!(
        server
            .logs()
            .contains("the settings of a business were changed")
    );
}

/// Waits for the message number `count`.
async fn arrived(mail: &SmtpServer, server: &Server, count: usize) -> Received {
    let started = Instant::now();
    while mail.messages().len() < count {
        let waited = started.elapsed();
        assert!(waited < Duration::from_secs(20), "{}", server.logs());
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    mail.messages()[count - 1].clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn emails_on_sqlite() {
    an_owner_chooses_the_emails(&Database::Sqlite).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn emails_on_postgres() {
    let Some(database) = support::postgres_database().await else {
        return;
    };
    an_owner_chooses_the_emails(&Database::Postgres(database)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn on_sqlite() {
    an_owner_manages_the_business(&Database::Sqlite).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn members_on_sqlite() {
    an_owner_names_and_removes_an_admin(&Database::Sqlite).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn members_on_postgres() {
    let Some(database) = support::postgres_database().await else {
        return;
    };
    an_owner_names_and_removes_an_admin(&Database::Postgres(database)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn on_postgres() {
    let Some(database) = support::postgres_database().await else {
        return;
    };
    an_owner_manages_the_business(&Database::Postgres(database)).await;
}
