//! Signing in to the panel, from the real binary to a mail server and back.

#![allow(clippy::expect_used, clippy::panic)]

#[path = "../../../crates/storage/tests/support/mod.rs"]
mod support;

#[path = "../../../crates/notify/tests/support/smtp_server.rs"]
mod smtp_server;

mod panel;
mod server;

use panel::{Browser, Database, OWNER, code, start};
use serde_json::json;
use server::Server;
use smtp_server::SmtpServer;

async fn an_owner_signs_in_with_the_code_of_the_email(database: &Database) {
    let mail = SmtpServer::start(&[]).await;
    let server = start(database, &mail);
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
    assert_eq!(browser.send("GET", "session", None), (200, session));

    // A member who is removed notices at once.
    database.remove_members(&server).await;
    let (status, session) = browser.send("GET", "session", None);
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

    assert_eq!(browser.send("POST", "sign-out", Some(&json!({}))).0, 200);
    assert_eq!(browser.send("GET", "session", None).0, 401);
    assert_eq!(mail.messages().len(), 2);

    let logs = server.logs();
    secrets.extend([challenge, "nobody@".to_owned(), "ana@".to_owned()]);
    // Says which one, not what: the output of a test is a log too.
    let is_logged = |secret: &String| support::panel::line_with(&logs, secret).is_some();
    let logged = secrets.iter().position(is_logged);
    assert_eq!(logged, None, "the position of a secret that was logged");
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
