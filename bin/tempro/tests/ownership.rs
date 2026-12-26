//! A business that changes owner, from the panel and by its operator, with the
//! emails that the real binary sends.

#![allow(clippy::expect_used, clippy::panic)]

#[path = "../../../crates/storage/tests/support/mod.rs"]
mod support;

#[path = "../../../crates/notify/tests/support/smtp_server.rs"]
mod smtp_server;

mod panel;
mod server;

use std::time::{Duration, Instant};

use panel::{Browser, Database, OWNER, code, start};
use serde_json::{Value, json};
use server::Server;
use smtp_server::{Received, SmtpServer};

const HEIR: &str = "heir@example.com";
const RESCUER: &str = "rescuer@example.com";
const TRANSFER: &str = "businesses/demo/ownership-transfer";

/// The two messages after the first `known`, by recipient: those of `HEIR`
/// first, then the others.
async fn two_more(mail: &SmtpServer, server: &Server, known: usize) -> [Received; 2] {
    let started = Instant::now();
    while mail.messages().len() < known + 2 {
        let waited = started.elapsed();
        assert!(waited < Duration::from_secs(20), "{}", server.logs());
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let mut messages = mail.messages()[known..].to_vec();
    messages.sort_by_key(|message| message.to != HEIR);
    messages.try_into().expect("two")
}

fn says(message: &Received, to: &str, text: &str) {
    assert_eq!(message.to, to);
    for part in ["text/plain", "text/html"] {
        let body = message.part(part);
        assert!(body.contains(text), "{body}");
    }
}

async fn signed_in<'a>(
    server: &'a Server,
    mail: &SmtpServer,
    email: &str,
    count: usize,
) -> Browser<'a> {
    let mut browser = Browser {
        server,
        cookies: Vec::new(),
    };
    let challenge = browser.ask(email);
    let (to, right) = code(mail, server, count).await;
    assert_eq!(to, email);
    assert_eq!(browser.write(&challenge, &right).0, 200);
    browser
}

fn role(browser: &mut Browser<'_>) -> Value {
    let (status, session) = browser.send("GET", "session", None);
    assert_eq!(status, 200);
    session["businesses"][0]["role"].clone()
}

async fn a_business_changes_owner(database: &Database) {
    let mail = SmtpServer::start(&[]).await;
    let server = start(database, &mail);
    let mut owner = signed_in(&server, &mail, OWNER, 1).await;

    let (_, members) = owner.send("GET", "businesses/demo/members", None);
    let headers = format!("If-Match: \"{}\"\r\n", members["version"]);
    let new = json!({ "email": HEIR, "role": "professional", "staff_id": null });
    let path = "businesses/demo/members";
    let (status, added) = owner.send_with("POST", path, &headers, Some(&new));
    assert_eq!(status, 201, "{added}");
    let offer = json!({ "member_id": added["id"], "previous_owner": "leaves" });
    let (status, made) = owner.send("POST", TRANSFER, Some(&offer));
    assert_eq!(status, 201, "{made}");
    let [invitation, notice] = two_more(&mail, &server, 1).await;
    says(&invitation, HEIR, "Nada cambia hasta que aceptes.");
    says(&notice, OWNER, HEIR);

    let mut heir = signed_in(&server, &mail, HEIR, 4).await;
    let id = made["transfer"]["id"].as_str().expect("id");
    let accept = format!("{TRANSFER}/{id}/accept");
    let (status, done) = heir.send("POST", &accept, Some(&json!({})));
    assert_eq!(status, 200, "{done}");
    assert_eq!(role(&mut heir), "owner");
    // Out of the business, and told all the same.
    assert_eq!(role(&mut owner), Value::Null);
    let [new, previous] = two_more(&mail, &server, 4).await;
    says(&new, HEIR, "es tuya desde ahora");
    says(&previous, OWNER, "Ya no eres miembro del negocio.");

    // The new owner loses their mailbox, and whoever runs the server helps.
    let args = [
        "owner",
        "transfer",
        "--business",
        "demo",
        "--email",
        RESCUER,
    ];
    let port = mail.address.port().to_string();
    let settings = [
        ("TEMPRO_SMTP__HOST", "127.0.0.1"),
        ("TEMPRO_SMTP__PORT", &*port),
        ("TEMPRO_SMTP__FROM", "bookings@book.example"),
    ];
    let given = database.command_with(&server, &args, &settings);
    assert!(given.status.success(), "{given:?}");
    let shown = String::from_utf8_lossy(&given.stdout).into_owned();
    assert!(!shown.contains("rescuer"), "{shown}");
    assert_eq!(role(&mut heir), "admin");
    let [previous, new] = two_more(&mail, &server, 6).await;
    says(&previous, HEIR, RESCUER);
    says(&new, RESCUER, "es tuya desde ahora");
    let mut rescuer = signed_in(&server, &mail, RESCUER, 9).await;
    assert_eq!(role(&mut rescuer), "owner");

    // Without the mail settings it works too, and says that nobody is told.
    let args = ["owner", "transfer", "--business", "demo", "--email", HEIR];
    let args = [&args[..], &["--remove-previous"]].concat();
    let given = database.command(&server, &args);
    assert!(given.status.success(), "{given:?}");
    let shown = String::from_utf8_lossy(&given.stdout).into_owned();
    assert!(shown.contains("TEMPRO_SMTP__HOST"), "{shown}");
    assert_eq!(role(&mut heir), "owner");
    assert_eq!(role(&mut rescuer), Value::Null);
    let again = database.command(&server, &args);
    assert!(!again.status.success());
    let error = String::from_utf8_lossy(&again.stderr).into_owned();
    assert!(error.contains("already the owner"), "{error}");
    assert_eq!(mail.messages().len(), 9);

    let logs = server.logs();
    for private in ["owner@", "heir@", "rescuer@", id] {
        let line = support::panel::line_with(&logs, private);
        assert!(line.is_none(), "{private} was logged");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn on_sqlite() {
    a_business_changes_owner(&Database::Sqlite).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn on_postgres() {
    let Some(database) = support::postgres_database().await else {
        return;
    };
    a_business_changes_owner(&Database::Postgres(database)).await;
}
