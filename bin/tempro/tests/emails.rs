//! The emails of a booking, from the real binary to a mail server: they
//! arrive, and their links manage the booking.

#![allow(clippy::expect_used, clippy::panic)]

#[path = "../../../crates/storage/tests/support/mod.rs"]
mod support;

#[path = "../../../crates/notify/tests/support/smtp_server.rs"]
mod smtp_server;

mod server;

use std::process::Command;
use std::time::{Duration, Instant};

use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};
use server::Server;
use smtp_server::{Received, SmtpServer};
use sqlx::{Connection as _, PgConnection, SqliteConnection};

const PASSWORD: &str = "0012-correct-horse";
const LINK: &str = "https://book.example/b/demo/booking#";

/// Waits for the message number `count` and returns it.
async fn nth(mail: &SmtpServer, server: &Server, count: usize) -> Received {
    let started = Instant::now();
    loop {
        let messages = mail.messages();
        assert!(messages.len() <= count, "one more than expected");
        if let Some(message) = messages.get(count - 1) {
            return message.clone();
        }
        let waited = started.elapsed();
        if waited > Duration::from_secs(20) {
            let logs = server.logs();
            let logs: Vec<_> = logs.lines().filter(|l| !l.contains("sqlx")).collect();
            panic!("message {count} did not arrive:\n{}", logs.join("\n"));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The token of the link, the same in both bodies.
fn token_of(message: &Received) -> String {
    let text = message.part("text/plain");
    let (_, rest) = text.split_once(LINK).expect("a link");
    let token = rest.lines().next().expect("token").trim().to_owned();
    let html = message.part("text/html");
    assert!(html.contains(&format!("href=\"{LINK}{token}\"")), "{html}");
    token
}

fn start_of(message: &Received) -> String {
    let calendar = message.part("text/calendar");
    let line = calendar.lines().find_map(|l| l.strip_prefix("DTSTART:"));
    line.expect("start").to_owned()
}

fn compact(start: &Value) -> String {
    let start: Timestamp = start.as_str().expect("start").parse().expect("timestamp");
    start.strftime("%Y%m%dT%H%M%SZ").to_string()
}

enum Database {
    Sqlite,
    Postgres(support::PostgresDatabase),
}

impl Database {
    fn settings(&self) -> Vec<(&str, &str)> {
        match self {
            Self::Sqlite => vec![("TEMPRO_DATABASE_URL", "sqlite://data/tempro.db?mode=rwc")],
            Self::Postgres(database) => vec![
                ("TEMPRO_DATABASE_URL", &database.app_url),
                ("TEMPRO_MIGRATION_DATABASE_URL", &database.admin_url),
            ],
        }
    }

    /// Moves the appointments and the jobs `seconds` closer: whole minutes,
    /// as every appointment.
    async fn let_time_pass(&self, server: &Server, seconds: i64) {
        const TABLES: [&str; 2] = [
            "agenda_entries SET start_at = start_at - by, service_end = service_end - by, \
             blocked_until = blocked_until - by",
            "jobs SET run_at = run_at - by",
        ];
        for table in TABLES {
            match self {
                Self::Sqlite => {
                    let path = server.dir.join("data/tempro.db");
                    let path = path.to_string_lossy().replace('\\', "/");
                    let url = format!("sqlite://{path}");
                    let mut database = SqliteConnection::connect(&url).await.expect("open");
                    let sql = format!("UPDATE {}", table.replace("by", &seconds.to_string()));
                    let sql = sqlx::AssertSqlSafe(sql);
                    let done = sqlx::query(sql).execute(&mut database).await;
                    assert!(done.expect("update").rows_affected() > 0);
                }
                Self::Postgres(database) => {
                    let mut admin = PgConnection::connect(&database.admin_url)
                        .await
                        .expect("open");
                    let by = format!("interval '{seconds} seconds'");
                    let sql = sqlx::AssertSqlSafe(format!("UPDATE {}", table.replace("by", &by)));
                    let done = sqlx::query(sql).execute(&mut admin).await;
                    assert!(done.expect("update").rows_affected() > 0);
                }
            }
        }
    }

    /// For a booking that moved from `first` to `last`, with a reminder each.
    async fn let_reminders_come(&self, server: &Server, first: &Value, last: &Value) {
        // The day before the first start: its reminder is too early for the new
        // one, and waits for it.
        let day_before = |start: &Value| -> i64 {
            let start: Timestamp = start.as_str().expect("start").parse().expect("timestamp");
            let until = start - SignedDuration::from_hours(23) - Timestamp::now();
            until.as_mins() * 60
        };
        let (stale, due) = (day_before(first), day_before(last));
        assert!(due - stale > 2 * 3600, "the starts are too close");
        self.let_time_pass(server, stale).await;
        let began = Instant::now();
        while !server.logs().contains("TooEarly") {
            assert!(began.elapsed() < Duration::from_secs(30), "no job ran");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }

        // The day before the new one: two jobs are due, and one sends.
        self.let_time_pass(server, due - stale).await;
    }
}

async fn a_customer_manages_the_booking_from_the_emails(database: &Database) {
    let mail = SmtpServer::start(&[]).await;
    let port = mail.address.port().to_string();
    let mut settings = database.settings();
    settings.extend([
        ("TEMPRO_PUBLIC_URL", "https://book.example"),
        ("TEMPRO_SMTP__HOST", "127.0.0.1"),
        ("TEMPRO_SMTP__PORT", &port),
        ("TEMPRO_SMTP__TLS", "none"),
        ("TEMPRO_SMTP__USERNAME", "tempro"),
        ("TEMPRO_SMTP__PASSWORD", PASSWORD),
        ("TEMPRO_SMTP__FROM", "bookings@book.example"),
    ]);
    let server = Server::start(&settings);

    let business = server.send(("GET", ""), None, None, 200);
    let service = business["services"][0]["id"].as_str().expect("id");
    let from = (Timestamp::now() + SignedDuration::from_hours(72)).strftime("%Y-%m-%d");
    let query = format!("/availability?service_id={service}&from={from}&days=7");
    let days = server.send(("GET", &query), None, None, 200);
    let starts: Vec<&Value> = days["days"]
        .as_array()
        .expect("days")
        .iter()
        .flat_map(|day| day["starts"].as_array().expect("starts"))
        .collect();
    let (first, last) = (starts[0], starts[starts.len() - 1]);

    let book = json!({
        "service_id": service,
        "start": first,
        "customer": {
            "name": "Ana Secreta",
            "phone": "+34600111222",
            "email": "ana@mail.example",
        },
    });
    let created = server.send(("POST", "/bookings"), None, Some(&book), 201);
    let original = created["manage_token"].as_str().expect("token").to_owned();

    let confirmation = nth(&mail, &server, 1).await;
    assert_eq!(confirmation.from, "bookings@book.example");
    assert_eq!(confirmation.to, "ana@mail.example");
    let shown_from = confirmation.header("From");
    let name = business["name"].as_str().expect("name");
    assert!(shown_from.contains(name), "{shown_from}");
    assert_eq!(start_of(&confirmation), compact(first));
    let calendar = confirmation.part("text/calendar");
    let booking = created["booking"]["id"].as_str().expect("id");
    assert!(calendar.contains(&format!("\r\nUID:{booking}@tempro\r\n")));
    let confirmed = token_of(&confirmation);
    assert_ne!(confirmed, original);
    let viewed = server.send(("GET", "/booking"), Some(&confirmed), None, 200);
    assert_eq!(viewed, created["booking"]);

    let to = json!({ "start": last });
    let path = ("POST", "/booking/reschedule");
    server.send(path, Some(&confirmed), Some(&to), 200);
    let rescheduled = nth(&mail, &server, 2).await;
    assert_eq!(start_of(&rescheduled), compact(last));
    let moved = token_of(&rescheduled);

    database.let_reminders_come(&server, first, last).await;
    let reminder = nth(&mail, &server, 3).await;
    assert!(!reminder.has_part("text/calendar"));
    let last_token = token_of(&reminder);

    // Every link of the booking goes on working.
    for token in [&original, &confirmed, &moved, &last_token] {
        server.send(("GET", "/booking"), Some(token), None, 200);
    }
    server.send(("POST", "/booking/cancel"), Some(&last_token), None, 200);
    let cancelled = nth(&mail, &server, 4).await;
    let text = cancelled.part("text/plain");
    assert!(text.contains("https://book.example/b/demo"), "{text}");
    assert!(!cancelled.raw.contains("booking#"));

    // Nothing else arrives, not even the reminder of the first start.
    tokio::time::sleep(Duration::from_secs(5)).await;
    let messages = mail.messages();
    assert_eq!(messages.len(), 4);
    let mut ids: Vec<_> = messages.iter().map(|m| m.header("Message-ID")).collect();
    ids.dedup();
    assert_eq!(ids.len(), 4);
    for message in &messages {
        assert!(!message.raw.contains("Secreta"), "the name is not repeated");
    }

    let logs = server.logs();
    assert!(
        logs.contains("customers get the emails that each business chose"),
        "{logs}"
    );
    for private in [
        &*original,
        &*confirmed,
        &*moved,
        &*last_token,
        PASSWORD,
        "ana@mail.example",
        "Secreta",
        "600111222",
    ] {
        assert!(!logs.contains(private), "{private} was logged");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn on_sqlite() {
    a_customer_manages_the_booking_from_the_emails(&Database::Sqlite).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn on_postgres() {
    let Some(database) = support::postgres_database().await else {
        return;
    };
    a_customer_manages_the_booking_from_the_emails(&Database::Postgres(database)).await;
}

/// Before anything is migrated, and without repeating the password.
#[test]
fn half_a_mail_server_stops_the_start() {
    let host = ("TEMPRO_SMTP__HOST", "smtp.example.com");
    let from = ("TEMPRO_SMTP__FROM", "bookings@example.com");
    let password = ("TEMPRO_SMTP__PASSWORD", PASSWORD);
    for (settings, named) in [
        (&[host][..], "TEMPRO_SMTP__FROM"),
        (&[host, from], "TEMPRO_PUBLIC_URL"),
        (&[host, from, password], "TEMPRO_SMTP__USERNAME"),
    ] {
        let dir = std::env::temp_dir().join(format!("tempro-emails-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let mut command = Command::new(env!("CARGO_BIN_EXE_tempro"));
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("TEMPRO_") {
                command.env_remove(name);
            }
        }
        let run = command
            .current_dir(&dir)
            .envs(settings.iter().copied())
            .env("TEMPRO_LISTEN", "127.0.0.1:0")
            .arg("serve")
            .output()
            .expect("run tempro");
        let error = String::from_utf8_lossy(&run.stderr);
        assert!(!run.status.success(), "{error}");
        assert!(error.contains(named), "{error}");
        assert!(!error.contains(PASSWORD), "{error}");
        assert!(!dir.join("data").exists(), "no database was created");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
