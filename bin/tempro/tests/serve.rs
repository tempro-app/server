//! `tempro serve` as the real binary with demo data: a customer books and
//! manages an appointment over HTTP, on both databases.

#![allow(clippy::expect_used, clippy::panic)]

#[path = "../../../crates/storage/tests/support/mod.rs"]
mod support;

mod server;

use std::time::Duration;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde_json::{Value, json};
use server::Server;

fn a_customer_books_and_manages_an_appointment(database: &[(&str, &str)]) {
    let server = Server::start(database);
    let business = server.send(("GET", ""), None, None, 200);
    assert_eq!(business["services"].as_array().expect("services").len(), 3);
    let service = business["services"][0]["id"].as_str().expect("id");
    let staff = business["staff"][0]["id"].as_str().expect("id");

    let today = TimeZone::UTC.to_datetime(Timestamp::now()).date();
    let from = today.tomorrow().expect("tomorrow");
    let query = format!("/availability?service_id={service}&staff_id={staff}&from={from}&days=7");
    let days = server.send(("GET", &query), None, None, 200);
    let starts: Vec<&Value> = days["days"]
        .as_array()
        .expect("days")
        .iter()
        .flat_map(|day| day["starts"].as_array().expect("starts"))
        .collect();
    let (first, last) = (starts[0], starts[starts.len() - 1]);

    let phone = "+34600111222";
    let book = json!({
        "service_id": service,
        "staff_id": staff,
        "start": first,
        "customer": { "name": "Ana", "phone": phone },
    });
    let bookings = ("POST", "/bookings");
    let created = server.send(bookings, None, Some(&book), 201);
    let secret = created["manage_token"].as_str().expect("token");
    let refused = server.send(bookings, None, Some(&book), 409);
    assert_eq!(refused["error"]["code"], "slot_unavailable");

    let token = Some(secret);
    let viewed = server.send(("GET", "/booking"), token, None, 200);
    assert_eq!(viewed, created["booking"]);
    let start = json!({ "start": last });
    let moved = server.send(("POST", "/booking/reschedule"), token, Some(&start), 200);
    assert_eq!(moved["start"], *last);
    let cancelled = server.send(("POST", "/booking/cancel"), token, None, 200);
    assert_eq!(cancelled["status"], "cancelled");
    server.send(("GET", "/booking"), None, None, 401);

    let logs = server.logs();
    assert!(logs.contains("booking created"), "{logs}");
    for private in [secret, "600111222"] {
        assert!(!logs.contains(private), "{private} was logged");
    }
}

#[test]
fn on_sqlite() {
    a_customer_books_and_manages_an_appointment(&[(
        "TEMPRO_DATABASE_URL",
        "sqlite://data/tempro.db?mode=rwc",
    )]);
}

#[tokio::test(flavor = "multi_thread")]
async fn on_postgres() {
    let Some(database) = support::postgres_database().await else {
        return;
    };
    a_customer_books_and_manages_an_appointment(&[
        ("TEMPRO_DATABASE_URL", &database.app_url),
        ("TEMPRO_MIGRATION_DATABASE_URL", &database.admin_url),
    ]);
}

/// Cancels without a token: the cheapest write there is.
fn write_as(server: &Server, forwarded_for: &str) -> u16 {
    let path = "/v1/businesses/demo/booking/cancel";
    let header = format!("X-Forwarded-For: {forwarded_for}\r\n");
    let reply = server.try_send_with("POST", path, &header, None, None);
    reply.expect("a response").0
}

const TWO_WRITES: [(&str, &str); 3] = [
    ("TEMPRO_DATABASE_URL", "sqlite://data/tempro.db?mode=rwc"),
    ("TEMPRO_RATE_LIMIT__WRITE_BURST", "2"),
    ("TEMPRO_RATE_LIMIT__WRITE_PER_MINUTE", "1"),
];

#[test]
fn a_client_cannot_evade_the_limit_with_a_header() {
    let server = Server::start(&TWO_WRITES);
    assert_eq!(write_as(&server, "203.0.113.1"), 401);
    assert_eq!(write_as(&server, "203.0.113.2"), 401);
    assert_eq!(write_as(&server, "203.0.113.3"), 429);
    // Reading and the probes go on.
    server.send(("GET", ""), None, None, 200);
    let ready = server.try_send("GET", "/readyz", None, None);
    assert_eq!(ready.expect("a response").0, 200);
}

#[test]
fn clients_behind_a_trusted_proxy_have_a_limit_each() {
    let mut settings = TWO_WRITES.to_vec();
    settings.push(("TEMPRO_TRUSTED_PROXIES", "127.0.0.1"));
    let server = Server::start(&settings);
    for client in ["203.0.113.1", "203.0.113.2"] {
        assert_eq!(write_as(&server, client), 401);
        assert_eq!(write_as(&server, &format!("198.51.100.9, {client}")), 401);
        assert_eq!(write_as(&server, &format!("198.51.100.8, {client}")), 429);
    }
}

/// Without a mail server it sends nothing, but it still forgets the addresses
/// of a transfer. While nothing is due it only reads.
#[test]
fn without_a_mail_server_the_worker_only_forgets_transfers() {
    let database = [("TEMPRO_DATABASE_URL", "sqlite://data/tempro.db?mode=rwc")];
    let server = Server::start(&database);
    // More than one poll interval.
    std::thread::sleep(Duration::from_secs(3));
    let logs = server.logs();
    let lines = |text: &str| logs.lines().filter(|line| line.contains(text)).count();
    let started = logs
        .lines()
        .find(|line| line.contains("job worker started"));
    let started = started.expect("a worker");
    assert!(started.contains("panel.ownership_forget"), "{started}");
    assert_eq!(started.matches("JobKind").count(), 1, "{started}");
    assert_eq!(
        lines("cannot claim jobs") + lines("UPDATE jobs"),
        0,
        "{logs}"
    );
    // The other roles still say so.
    let missing = "role selected but not implemented yet";
    assert_eq!(lines(missing), 2, "{logs}");
    for line in logs.lines().filter(|line| line.contains(missing)) {
        assert!(!line.contains("worker"), "{line}");
    }
}

#[test]
fn a_qr_code_needs_the_public_address() {
    for (public_url, expected, shown) in [
        (
            "https://book.example/",
            200,
            "<title>https://book.example/b/demo?src=qr</title>",
        ),
        ("", 404, "Page not found"),
    ] {
        let server = Server::start(&[
            ("TEMPRO_DATABASE_URL", "sqlite://data/tempro.db?mode=rwc"),
            ("TEMPRO_PUBLIC_URL", public_url),
        ]);
        let reply = server.try_send_raw("GET", "/b/demo/qr.svg", "", None, None);
        let (status, body) = reply.expect("a response");
        assert_eq!(status, expected, "{body}");
        assert!(body.contains(shown), "{body}");
    }
}
