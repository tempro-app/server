//! `tempro serve` as the real binary with demo data: a customer books and
//! manages an appointment over HTTP, on both databases.

#![allow(clippy::expect_used, clippy::panic)]

#[path = "../../../crates/storage/tests/support/mod.rs"]
mod support;

use std::fs::File;
use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde_json::{Value, json};
use uuid::Uuid;

/// A running server; stopped, and its directory removed, on drop.
struct Server {
    process: Child,
    address: SocketAddr,
    dir: PathBuf,
}

impl Server {
    fn start(database: &[(&str, &str)]) -> Self {
        let dir = std::env::temp_dir().join(format!("tempro-serve-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        // Free right now: the server binds it again a moment later.
        let address = TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .expect("port");
        let logs = File::create(dir.join("logs")).expect("log file");
        let mut command = Command::new(env!("CARGO_BIN_EXE_tempro"));
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("TEMPRO_") {
                command.env_remove(name);
            }
        }
        let process = command
            .current_dir(&dir)
            .envs(database.iter().copied())
            .env("TEMPRO_LISTEN", address.to_string())
            .env("TEMPRO_SEED_DEMO", "true")
            .env("RUST_LOG", "trace")
            .arg("serve")
            .stdout(logs.try_clone().expect("log file"))
            .stderr(logs)
            .spawn()
            .expect("run tempro");
        let server = Self {
            process,
            address,
            dir,
        };
        let started = Instant::now();
        while server.try_send("GET", "/readyz", None, None).map(|r| r.0) != Some(200) {
            let waited = started.elapsed();
            assert!(waited < Duration::from_mins(1), "{}", server.logs());
            std::thread::sleep(Duration::from_millis(50));
        }
        server
    }

    fn logs(&self) -> String {
        std::fs::read_to_string(self.dir.join("logs")).expect("logs")
    }

    fn try_send(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: Option<&Value>,
    ) -> Option<(u16, Value)> {
        self.try_send_with(method, path, "", token, body)
    }

    /// `headers` are complete lines.
    fn try_send_with(
        &self,
        method: &str,
        path: &str,
        headers: &str,
        token: Option<&str>,
        body: Option<&Value>,
    ) -> Option<(u16, Value)> {
        let (status, body) = self.try_send_raw(method, path, headers, token, body)?;
        Some((status, serde_json::from_str(&body).ok()?))
    }

    fn try_send_raw(
        &self,
        method: &str,
        path: &str,
        headers: &str,
        token: Option<&str>,
        body: Option<&Value>,
    ) -> Option<(u16, String)> {
        let mut stream = TcpStream::connect(self.address).ok()?;
        let token = token.map_or(String::new(), |t| format!("Authorization: Bearer {t}\r\n"));
        let body = body.map(Value::to_string).unwrap_or_default();
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n{headers}{token}\
             Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .ok()?;
        let mut response = String::new();
        stream.read_to_string(&mut response).ok()?;
        let status = response.split(' ').nth(1)?.parse().ok()?;
        let (_, body) = response.split_once("\r\n\r\n")?;
        Some((status, body.to_owned()))
    }

    #[track_caller]
    fn send(
        &self,
        (method, path): (&str, &str),
        token: Option<&str>,
        body: Option<&Value>,
        expected: u16,
    ) -> Value {
        let path = format!("/v1/businesses/demo{path}");
        let (status, body) = self
            .try_send(method, &path, token, body)
            .expect("a response");
        assert_eq!(status, expected, "{method} {path}: {body}");
        body
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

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

/// No kind of job has a handler yet: an idle worker must cost nothing.
#[test]
fn the_worker_role_leaves_the_database_alone_without_handlers() {
    let database = [("TEMPRO_DATABASE_URL", "sqlite://data/tempro.db?mode=rwc")];
    let server = Server::start(&database);
    // More than one poll interval.
    std::thread::sleep(Duration::from_secs(3));
    let logs = server.logs();
    let lines = |text: &str| logs.lines().filter(|line| line.contains(text)).count();
    assert_eq!(lines("the job queue is not polled"), 1, "{logs}");
    assert_eq!(lines("FROM jobs") + lines("UPDATE jobs"), 0, "{logs}");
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
