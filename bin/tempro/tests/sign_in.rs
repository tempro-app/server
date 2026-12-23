//! Signing in to the panel, from the real binary to a mail server and back.

#![allow(clippy::expect_used, clippy::panic)]

#[path = "../../../crates/storage/tests/support/mod.rs"]
mod support;

#[path = "../../../crates/notify/tests/support/smtp_server.rs"]
mod smtp_server;

mod server;

use std::process::{Command, Output};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use server::Server;
use smtp_server::SmtpServer;
use sqlx::{Connection as _, PgConnection, SqliteConnection};

const OWNER: &str = "owner@example.com";
const ORIGIN: &str = "https://book.example";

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

    async fn remove_members(&self, server: &Server) {
        const REMOVE: &str = "DELETE FROM members";
        let removed = match self {
            Self::Sqlite => {
                let path = server.dir.join("data/tempro.db");
                let path = path.to_string_lossy().replace('\\', "/");
                let database = SqliteConnection::connect(&format!("sqlite://{path}")).await;
                let mut database = database.expect("open");
                let done = sqlx::query(REMOVE).execute(&mut database).await;
                done.expect("delete").rows_affected()
            }
            Self::Postgres(database) => {
                let database = PgConnection::connect(&database.admin_url).await;
                let mut database = database.expect("open");
                let done = sqlx::query(REMOVE).execute(&mut database).await;
                done.expect("delete").rows_affected()
            }
        };
        assert_eq!(removed, 1);
    }

    /// Runs `tempro owner add` beside the server.
    fn add_owner(&self, server: &Server, business: &str, email: &str) -> Output {
        Command::new(env!("CARGO_BIN_EXE_tempro"))
            .current_dir(&server.dir)
            .envs(self.settings())
            .args(["owner", "add", "--business", business, "--email", email])
            .output()
            .expect("run tempro")
    }
}

/// A browser with its cookies.
struct Browser<'a> {
    server: &'a Server,
    cookies: Vec<String>,
}

impl Browser<'_> {
    fn send(&mut self, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let cookies = self.cookies.join("; ");
        let headers = format!("Origin: {ORIGIN}\r\nCookie: {cookies}\r\n");
        let path = format!("/v1/panel/{path}");
        let reply = self
            .server
            .exchange(method, &path, &headers, None, Some(body));
        let (status, headers, body) = reply.expect("a response");
        for line in headers.lines() {
            let Some(cookie) = line.strip_prefix("set-cookie: ") else {
                continue;
            };
            assert!(
                cookie.ends_with("; HttpOnly; SameSite=Strict; Secure"),
                "{cookie}"
            );
            let (pair, _) = cookie.split_once(';').expect("attributes");
            let (name, value) = pair.split_once('=').expect("value");
            assert!(name.starts_with("__Host-tempro_"), "{name}");
            self.cookies
                .retain(|known| !known.starts_with(&format!("{name}=")));
            if !value.is_empty() {
                self.cookies.push(pair.to_owned());
            }
        }
        (status, serde_json::from_str(&body).expect("JSON"))
    }

    fn ask(&mut self, email: &str) -> String {
        let (status, sent) = self.send("POST", "sign-in/code", &json!({ "email": email }));
        assert_eq!(status, 202, "{sent}");
        sent["challenge"].as_str().expect("challenge").to_owned()
    }

    fn write(&mut self, challenge: &str, code: &str) -> (u16, Value) {
        let body = json!({ "challenge": challenge, "code": code });
        self.send("POST", "sign-in", &body)
    }
}

/// Waits for the message number `count`, and returns its recipient and code.
async fn code(mail: &SmtpServer, server: &Server, count: usize) -> (String, String) {
    let started = Instant::now();
    while mail.messages().len() < count {
        let waited = started.elapsed();
        assert!(waited < Duration::from_secs(20), "{}", server.logs());
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let message = mail.messages()[count - 1].clone();
    let text = message.part("text/plain");
    let digits = |line: &&str| line.len() == 6 && line.bytes().all(|b| b.is_ascii_digit());
    let code = text.lines().map(str::trim).find(digits).expect("a code");
    assert!(!message.header("Subject").contains(code));
    (message.to, code.to_owned())
}

async fn an_owner_signs_in_with_the_code_of_the_email(database: &Database) {
    let mail = SmtpServer::start(&[]).await;
    let port = mail.address.port().to_string();
    let mut settings = database.settings();
    settings.extend([
        ("TEMPRO_PUBLIC_URL", ORIGIN),
        ("TEMPRO_SMTP__HOST", "127.0.0.1"),
        ("TEMPRO_SMTP__PORT", &port),
        ("TEMPRO_SMTP__TLS", "none"),
        ("TEMPRO_SMTP__FROM", "bookings@book.example"),
    ]);
    let server = Server::start(&settings);
    let mut browser = Browser {
        server: &server,
        cookies: Vec::new(),
    };

    // Nobody gets an email at an address that is no member's.
    browser.ask("nobody@example.com");
    let challenge = browser.ask(OWNER);
    let (to, right) = code(&mail, &server, 1).await;
    assert_eq!(to, OWNER);
    let wrong = if right == "000000" {
        "000001"
    } else {
        "000000"
    };
    let refused = browser.write(&challenge, wrong);
    assert_eq!(refused.0, 422);
    let (status, session) = browser.write(&challenge, &right);
    assert_eq!(status, 200, "{session}");
    assert_eq!(session["email"], OWNER);
    assert_eq!(session["businesses"][0]["slug"], "demo");
    assert_eq!(session["businesses"][0]["role"], "owner");
    let mut secrets = vec![challenge.clone(), right.clone()];
    secrets.extend(browser.cookies.iter().filter_map(|cookie| {
        let (_, value) = cookie.split_once('=')?;
        Some(value.to_owned())
    }));
    assert_eq!(secrets.len(), 4);

    // The code worked once, and its answer is that of a wrong one.
    let mut other = Browser {
        server: &server,
        cookies: Vec::new(),
    };
    assert_eq!(other.write(&challenge, &right), refused);
    assert_eq!(browser.send("GET", "session", &json!({})), (200, session));

    // A member who is removed notices at once.
    database.remove_members(&server).await;
    let (status, session) = browser.send("GET", "session", &json!({}));
    assert_eq!((status, &session["businesses"]), (200, &json!([])));

    let unknown = database.add_owner(&server, "nowhere", "ana@mail.example");
    assert!(!unknown.status.success());
    let added = database.add_owner(&server, "demo", "ana@mail.example");
    assert!(added.status.success(), "{added:?}");
    let twice = database.add_owner(&server, "demo", "luis@mail.example");
    let error = String::from_utf8_lossy(&twice.stderr);
    assert!(!twice.status.success());
    assert!(error.contains("already has an owner"), "{error}");
    let challenge = other.ask("ana@mail.example");
    let (to, right) = code(&mail, &server, 2).await;
    assert_eq!(to, "ana@mail.example");
    assert_eq!(other.write(&challenge, &right).0, 200);

    assert_eq!(browser.send("POST", "sign-out", &json!({})).0, 200);
    assert_eq!(browser.send("GET", "session", &json!({})).0, 401);
    assert_eq!(mail.messages().len(), 2);

    let logs = server.logs();
    secrets.extend([challenge, "nobody@".to_owned(), "ana@".to_owned()]);
    for secret in &secrets {
        // Six digits could be part of anything, such as a duration.
        let shown = |line: &&str| match secret.len() {
            6 => line
                .split(|c: char| !c.is_ascii_alphanumeric() && c != '.')
                .any(|word| word == secret),
            _ => line.contains(secret.as_str()),
        };
        let line = logs.lines().find(shown);
        assert!(line.is_none(), "{secret} was logged: {line:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn on_sqlite() {
    an_owner_signs_in_with_the_code_of_the_email(&Database::Sqlite).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn on_postgres() {
    let Some(database) = support::postgres_database().await else {
        return;
    };
    an_owner_signs_in_with_the_code_of_the_email(&Database::Postgres(database)).await;
}

#[test]
fn without_a_mail_server_it_starts_and_says_that_nobody_can_sign_in() {
    let server = Server::start(&Database::Sqlite.settings());
    let headers = "Sec-Fetch-Site: same-origin\r\n";
    let body = json!({ "email": OWNER });
    let path = "/v1/panel/sign-in/code";
    let reply = server.try_send_with("POST", path, headers, None, Some(&body));
    let (status, body) = reply.expect("a response");
    assert_eq!(
        (status, &body["error"]["code"]),
        (503, &json!("sign_in_unavailable"))
    );
    assert!(server.logs().contains("nobody can sign in to the panel"));
}
