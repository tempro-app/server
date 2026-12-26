//! A browser at the panel of the real binary, and the emails with its codes.

#![allow(dead_code, unreachable_pub)]

use std::process::{Command, Output};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sqlx::{Connection as _, PgConnection, SqliteConnection};

use crate::server::Server;
use crate::smtp_server::SmtpServer;
use crate::support;

pub const OWNER: &str = "owner@example.com";
pub const ORIGIN: &str = "https://book.example";

pub enum Database {
    Sqlite,
    Postgres(support::PostgresDatabase),
}

impl Database {
    pub fn settings(&self) -> Vec<(&str, &str)> {
        match self {
            Self::Sqlite => vec![("TEMPRO_DATABASE_URL", "sqlite://data/tempro.db?mode=rwc")],
            Self::Postgres(database) => vec![
                ("TEMPRO_DATABASE_URL", &database.app_url),
                ("TEMPRO_MIGRATION_DATABASE_URL", &database.admin_url),
            ],
        }
    }

    pub async fn remove_members(&self, server: &Server) {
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
    pub fn add_owner(&self, server: &Server, business: &str, email: &str) -> Output {
        let args = ["owner", "add", "--business", business, "--email", email];
        self.command(server, &args)
    }

    /// Runs `tempro` beside the server, without its mail settings.
    pub fn command(&self, server: &Server, args: &[&str]) -> Output {
        self.command_with(server, args, &[])
    }

    pub fn command_with(&self, server: &Server, args: &[&str], more: &[(&str, &str)]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_tempro"))
            .current_dir(&server.dir)
            .envs(self.settings())
            .envs(more.iter().copied())
            .args(args)
            .output()
            .expect("run tempro")
    }
}

/// A browser with its cookies.
pub struct Browser<'a> {
    pub server: &'a Server,
    pub cookies: Vec<String>,
}

impl Browser<'_> {
    pub fn send(&mut self, method: &str, path: &str, body: Option<&Value>) -> (u16, Value) {
        self.send_with(method, path, "", body)
    }

    /// `headers` are complete lines.
    pub fn send_with(
        &mut self,
        method: &str,
        path: &str,
        headers: &str,
        body: Option<&Value>,
    ) -> (u16, Value) {
        let cookies = self.cookies.join("; ");
        let headers = format!("Origin: {ORIGIN}\r\nCookie: {cookies}\r\n{headers}");
        let path = format!("/v1/panel/{path}");
        let reply = self.server.exchange(method, &path, &headers, None, body);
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

    pub fn ask(&mut self, email: &str) -> String {
        let (status, sent) = self.send("POST", "sign-in/code", Some(&json!({ "email": email })));
        assert_eq!(status, 202, "{sent}");
        sent["challenge"].as_str().expect("challenge").to_owned()
    }

    pub fn write(&mut self, challenge: &str, code: &str) -> (u16, Value) {
        let body = json!({ "challenge": challenge, "code": code });
        self.send("POST", "sign-in", Some(&body))
    }
}

/// Waits for the message number `count`, and returns its recipient and code.
pub async fn code(mail: &SmtpServer, server: &Server, count: usize) -> (String, String) {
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

/// A server that sends its emails to `mail`.
pub fn start(database: &Database, mail: &SmtpServer) -> Server {
    let port = mail.address.port().to_string();
    let mut settings = database.settings();
    settings.extend([
        ("TEMPRO_PUBLIC_URL", ORIGIN),
        ("TEMPRO_SMTP__HOST", "127.0.0.1"),
        ("TEMPRO_SMTP__PORT", &port),
        ("TEMPRO_SMTP__TLS", "none"),
        ("TEMPRO_SMTP__FROM", "bookings@book.example"),
    ]);
    Server::start(&settings)
}
