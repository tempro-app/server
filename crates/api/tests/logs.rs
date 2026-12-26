//! No token and no personal data in the logs, not even at the most verbose
//! level. A process of its own: the subscriber is global so that the threads
//! of the database drivers are captured too.

#![allow(clippy::expect_used)]

mod common;

use std::io::{self, Write};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::Request;
use common::support::business::business;
use common::support::ownership::hands_over;
use common::support::panel::{line_with, member};
use common::support::{Store, now, postgres, sqlite};
use common::{
    Api, Counter, FakeVerifier, ORIGIN, OTHER_PHONE, PHONE, panel_router, router_protected,
    router_with_emails, send, site_key, unlimited,
};
use serde_json::{Value, json};
use tempro_api::{BusinessStore, PanelStore, Protection, RateLimit, TrustedProxies};
use tempro_core::{CodeToIssue, PreviousOwner, Role, SignInCode, SignInId, TenantId};
use tracing_subscriber::filter::LevelFilter;
use uuid::Uuid;

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Write for Capture {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().expect("logs").extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Refuses a client several times and returns its address.
async fn refuse<S: BusinessStore>(store: S) -> String {
    let once = RateLimit::new(1, 1).expect("limit");
    let protection = Protection::new(once, once, TrustedProxies::default());
    let (router, _) = router_protected(store, protection);
    for (method, path, expected) in [
        ("GET", "", 404),
        ("GET", "", 429),
        ("GET", "", 429),
        ("POST", "/bookings", 415),
        ("POST", "/bookings", 429),
    ] {
        let uri = format!("/v1/businesses/nobody{path}");
        let request = Request::builder().method(method).uri(uri);
        let mut request = request.body(Body::empty()).expect("request");
        let peer = SocketAddr::from(([203, 0, 113, 77], 4711));
        request.extensions_mut().insert(ConnectInfo(peer));
        assert_eq!(send(&router, request).await.status.as_u16(), expected);
    }
    "203.0.113.77".to_owned()
}

/// Every endpoint, with successes, rejections and failures. Returns what
/// must not be logged.
async fn exercise<S: Store + BusinessStore>(store: S) -> Vec<String> {
    let mut api = Api::new(store.clone(), 1).await;
    // With emails on, commands also store jobs.
    (api.router, _) = router_with_emails(store.clone(), Arc::new(Counter::default()));
    api.get("").await.ok(200);
    api.availability("&from=2030-03-04").await.ok(200);
    let (_, token) = api.booked(PHONE, "2030-03-04T09:00:00Z").await;
    let key = Some(Uuid::new_v4());
    let body = api.booking(OTHER_PHONE, "2030-03-04T10:00:00Z");
    for _ in 0..2 {
        api.post("/bookings", None, key, Some(&body)).await.ok(201);
    }
    api.view(&token).await.ok(200);
    api.reschedule(&token, "2030-03-04T10:00:00Z").await;
    api.reschedule(&token, "2030-03-04T11:00:00Z").await.ok(200);
    api.cancel(&token).await.ok(200);

    let mut wrong = api.booking("+34699888777 ext", "2030-03-04T12:00:00Z");
    wrong["customer"]["email"] = json!("secret.person");
    api.book(&wrong).await;
    wrong["customer"]["name"] = json!({ "unexpected": "Secret Person" });
    api.book(&wrong).await;
    let guess = "f".repeat(64);
    api.view(&guess).await;

    let verifier = Arc::new(FakeVerifier::default());
    let mut guarded = api.clone();
    let protection = unlimited().with_verifier(verifier, site_key());
    (guarded.router, _) = router_protected(store, protection);
    let mut body = api.booking("+34600777999", "2030-03-04T13:00:00Z");
    for (proof, expected) in [("bad-pr00f", 403), ("good-pr00f", 201)] {
        body["turnstile_token"] = json!(proof);
        guarded.book(&body).await.ok(expected);
    }
    vec![
        "pr00f".to_owned(),
        "600777999".to_owned(),
        token,
        guess,
        "600111222".to_owned(),
        "600333444".to_owned(),
        "699888777".to_owned(),
        "Ana".to_owned(),
        "ana@".to_owned(),
        "ecret".to_owned(),
    ]
}

/// Changes the configuration, with successes and refusals. Returns the names
/// and reasons that must not be logged.
async fn manage(router: &Router, slug: &str, cookies: &str) -> Vec<String> {
    let shave = json!({
        "name": "Navajazo", "active": true, "duration_minutes": 30, "buffer_minutes": 0,
        "price": { "amount_minor": 1 },
    });
    let staff = json!({ "name": "Leovigildo", "active": true, "service_ids": [], "shifts": [] });
    let surgery = json!({
        "first_day": "2030-03-04", "last_day": "2030-03-04", "reason": "Appendectomy",
    });
    let bad = json!({ "name": "Navajazo", "reason": "Appendectomy", "first_day": "Leovigildo" });
    for (path, version, body, expected) in [
        ("services", 4, &shave, 201),
        ("services", 4, &shave, 412),
        ("staff", 5, &staff, 201),
        ("days-off", 6, &surgery, 201),
        ("days-off", 7, &bad, 422),
        ("services", 7, &bad, 422),
    ] {
        let request = Request::post(format!("/v1/panel/businesses/{slug}/{path}"))
            .header("origin", ORIGIN)
            .header("content-type", "application/json")
            .header("cookie", cookies)
            .header("if-match", format!("\"{version}\""))
            .body(Body::from(body.to_string()));
        let reply = send(router, request.expect("request")).await;
        assert_eq!(reply.status.as_u16(), expected, "{path}: {}", reply.body);
    }
    let request = Request::get(format!("/v1/panel/businesses/{slug}/configuration"))
        .header("cookie", cookies)
        .body(Body::empty());
    let found = send(router, request.expect("request")).await.ok(200);
    let private = ["Navajazo", "Leovigildo", "Appendectomy"];
    assert!(private.iter().all(|text| found.to_string().contains(text)));
    private.map(str::to_owned).to_vec()
}

/// Changes the members, with successes and refusals. Returns what must not be
/// logged.
async fn manage_members(router: &Router, slug: &str, cookies: &str) -> Vec<String> {
    let send_to = async |method: &str, path: &str, version: u32, body: Value| {
        let request = Request::builder()
            .method(method)
            .uri(format!("/v1/panel/businesses/{slug}/{path}"))
            .header("origin", ORIGIN)
            .header("content-type", "application/json")
            .header("cookie", cookies)
            .header("if-match", format!("\"{version}\""))
            .body(Body::from(body.to_string()));
        send(router, request.expect("request")).await
    };
    let new = |email: &str| json!({ "email": email, "role": "admin", "staff_id": null });
    let role = |role: &str| json!({ "role": role, "staff_id": null });
    let hired = "new.hire@salon.example";
    let added = send_to("POST", "members", 7, new(hired)).await.ok(201);
    let path = format!("members/{}", added["id"].as_str().expect("id"));
    for (method, path, version, body, expected) in [
        ("POST", "members", 7, new(hired), 412),
        ("POST", "members", 8, new(hired), 409),
        ("POST", "members", 8, new("wrong.hire"), 422),
        ("POST", "members", 8, json!({ "email": ["odd.hire"] }), 422),
        ("PUT", &*path, 8, role("odd.role"), 422),
        ("PUT", &*path, 8, role("owner"), 422),
        ("PUT", &*path, 8, role("professional"), 200),
        ("GET", "members", 9, json!({}), 200),
        ("DELETE", &*path, 9, json!({}), 200),
        ("DELETE", &*path, 10, json!({}), 404),
    ] {
        let reply = send_to(method, path, version, body).await;
        let context = format!("{method} {path}: {}", reply.body);
        assert_eq!(reply.status.as_u16(), expected, "{context}");
        if method == "GET" {
            assert!(context.contains(hired), "{context}");
        }
    }
    ["new.hire", "wrong.hire", "odd.hire", "odd.role"]
        .map(str::to_owned)
        .to_vec()
}

/// Offers the ownership to somebody new, with successes and refusals, and takes
/// it back. Returns what must not be logged.
async fn transfer<S: Store>(
    store: &S,
    tenant: TenantId,
    router: &Router,
    slug: &str,
    cookies: &str,
) -> Vec<String> {
    let heir = member(tenant, "the.heir@salon.example", Role::Admin);
    let id = heir.member.as_uuid();
    store.add_member(heir).await.expect("heir");
    let ask = async |method: &str, rest: &str, body: Value| {
        let request = Request::builder()
            .method(method)
            .uri(format!(
                "/v1/panel/businesses/{slug}/ownership-transfer{rest}"
            ))
            .header("origin", ORIGIN)
            .header("content-type", "application/json")
            .header("cookie", cookies)
            .body(Body::from(body.to_string()));
        send(router, request.expect("request")).await
    };
    let offer = json!({ "member_id": id, "previous_owner": "admin" });
    let odd = json!({ "member_id": id, "previous_owner": "odd.plan" });
    ask("POST", "", odd).await.ok(422);
    let made = ask("POST", "", offer.clone()).await.ok(201);
    assert!(made.to_string().contains("the.heir"));
    ask("POST", "", offer).await.ok(409);
    ask("GET", "", json!({})).await.ok(200);
    let own = format!("/{}", made["transfer"]["id"].as_str().expect("id"));
    let accept = format!("{own}/accept");
    ask("POST", &accept, json!({})).await.ok(403);
    ask("DELETE", &own, json!({})).await.ok(200);
    // Accepted by the operator, who writes the addresses down.
    let done = hands_over(
        tenant,
        "the.heir@salon.example",
        PreviousOwner::Admin,
        now(),
    );
    store.hand_over_ownership(done).await.expect("hand over");
    vec!["the.heir".to_owned(), "odd.plan".to_owned()]
}

/// Changes the settings, with successes and refusals. Returns what must not be
/// logged.
async fn manage_settings(router: &Router, slug: &str, cookies: &str) -> Vec<String> {
    let settings = |name: &str, locale: &str| {
        json!({
            "name": name, "locale": locale, "slot_step_minutes": 5,
            "buffer_policy": "may_exceed_closing", "min_advance_minutes": 0,
            "max_advance_minutes": 60, "min_notice_minutes": 0, "max_active_per_phone": 1,
            "emails": {
                "confirmation": false, "rescheduled": false, "cancelled": false,
                "reminder_hours": null,
            },
        })
    };
    let good = settings("Barbarroja", "es-ES");
    for (version, body, expected) in [
        (10, &good, 200),
        (10, &good, 412),
        (11, &settings("Barbarroja", "odd_locale"), 422),
        (11, &json!({ "name": ["Barbarroja"] }), 422),
    ] {
        let request = Request::put(format!("/v1/panel/businesses/{slug}/settings"))
            .header("origin", ORIGIN)
            .header("content-type", "application/json")
            .header("cookie", cookies)
            .header("if-match", format!("\"{version}\""))
            .body(Body::from(body.to_string()));
        let reply = send(router, request.expect("request")).await;
        assert_eq!(reply.status.as_u16(), expected, "{}", reply.body);
    }
    ["Barbarroja", "odd_locale"].map(str::to_owned).to_vec()
}

/// Asks for a code, signs in with it and out. Returns what must not be logged.
async fn sign_in<S: Store + BusinessStore + PanelStore>(store: S) -> Vec<String> {
    let business = business(&store, 1).await;
    let tenant = business.fixture.tenant;
    let owner = member(tenant, "the.owner@salon.example", Role::Owner);
    store.add_member(owner).await.expect("owner");
    let (router, _) = panel_router(store.clone(), true, |panel| panel);
    let post = async |path: &str, cookies: &str, body: Value| {
        let request = Request::post(format!("/v1/panel/{path}"))
            .header("origin", ORIGIN)
            .header("content-type", "application/json")
            .header("cookie", cookies)
            .body(Body::from(body.to_string()));
        send(&router, request.expect("request")).await
    };
    let email = json!({ "email": "the.owner@salon.example" });
    let sent = post("sign-in/code", "", email).await.ok(202);
    let challenge = sent["challenge"].as_str().expect("challenge").to_owned();
    let jobs = store.stored_jobs(tenant).await;
    let payload: Value = serde_json::from_str(&jobs[0].payload).expect("JSON");
    let id = payload["sign_in_id"].as_str().expect("id");
    let issue = CodeToIssue {
        tenant,
        request: SignInId::new(Uuid::parse_str(id).expect("uuid")),
        code: SignInCode::parse("918273").expect("code"),
        now: now(),
    };
    store.issue_code(issue).await.expect("issue");
    for (code, expected) in [("617283", 422), ("918273", 200)] {
        let body = json!({ "challenge": challenge, "code": code });
        let reply = post("sign-in", "", body).await;
        assert_eq!(reply.status.as_u16(), expected);
        if expected == 200 {
            let mut secrets = vec![challenge.clone(), "the.owner".to_owned()];
            secrets.extend(["617283".to_owned(), "918273".to_owned()]);
            let mut cookies = Vec::new();
            for cookie in reply.headers.get_all("set-cookie") {
                let cookie = cookie.to_str().expect("cookie");
                let (pair, _) = cookie.split_once(';').expect("attributes");
                let (_, value) = pair.split_once('=').expect("value");
                secrets.push(value.to_owned());
                cookies.push(pair.to_owned());
            }
            let cookies = cookies.join("; ");
            let slug = business.settings.slug.as_str();
            secrets.extend(manage(&router, slug, &cookies).await);
            secrets.extend(manage_members(&router, slug, &cookies).await);
            secrets.extend(manage_settings(&router, slug, &cookies).await);
            secrets.extend(transfer(&store, tenant, &router, slug, &cookies).await);
            let everywhere = post("sign-out/everywhere", &cookies, json!({})).await;
            everywhere.ok(200);
            return secrets;
        }
    }
    unreachable!("the second code is right")
}

#[tokio::test]
async fn logs_hold_no_token_and_no_personal_data() {
    let capture = Capture::default();
    let writer = capture.clone();
    tracing_subscriber::fmt()
        .with_max_level(LevelFilter::TRACE)
        .with_writer(move || writer.clone())
        .init();

    let env = sqlite().await;
    let mut secrets = exercise(env.store.clone()).await;
    secrets.extend(sign_in(env.store.clone()).await);
    secrets.push(refuse(env.store.clone()).await);
    env.store.pool().close().await;
    let mut servers = 1;
    if let Some(env) = postgres().await {
        secrets.extend(exercise(env.store.clone()).await);
        secrets.extend(sign_in(env.store.clone()).await);
        servers += 1;
    }

    let logs = String::from_utf8(capture.0.lock().expect("logs").clone()).expect("UTF-8");
    // The capture works: the API and the database driver are in it.
    assert_eq!(logs.matches("booking created").count(), 3 * servers);
    assert_eq!(logs.matches("somebody signed in").count(), servers);
    let changes = "the configuration of a business was changed";
    assert_eq!(logs.matches(changes).count(), 3 * servers);
    let changes = "the members of a business were changed";
    assert_eq!(logs.matches(changes).count(), 3 * servers);
    let changes = "the settings of a business were changed";
    assert_eq!(logs.matches(changes).count(), servers);
    for change in ["was offered", "was closed"] {
        assert_eq!(logs.matches(change).count(), servers, "{change}");
    }
    assert!(logs.contains("sqlx"), "the driver logs are captured");
    // One line for all the refusals of this minute.
    let refusals = logs
        .lines()
        .filter(|l| l.contains("TEMPRO_TRUSTED_PROXIES"));
    let refusals: Vec<_> = refusals.collect();
    assert_eq!(refusals.len(), 1, "{refusals:?}");
    assert!(refusals[0].contains("WARN"), "{refusals:?}");
    for secret in secrets {
        let line = line_with(&logs, &secret);
        assert!(line.is_none(), "{secret:?} was logged: {line:?}");
    }
}

/// With the same format as the server, colours included.
#[test]
fn a_code_that_is_logged_is_found_and_a_duration_is_not() {
    let shown = |log: fn()| {
        let capture = Capture::default();
        let writer = capture.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(true)
            .with_writer(move || writer.clone())
            .finish();
        tracing::subscriber::with_default(subscriber, log);
        let logs = String::from_utf8(capture.0.lock().expect("logs").clone()).expect("UTF-8");
        assert!(logs.contains("918273"), "{logs}");
        line_with(&logs, "918273").is_some()
    };
    assert!(shown(|| tracing::info!(code = "918273", "sent")));
    assert!(shown(|| tracing::info!(code = %"918273", "sent")));
    assert!(shown(|| tracing::info!("the code is 918273.")));
    assert!(shown(|| tracing::info!(r#"{{"code":"918273"}}"#)));
    assert!(shown(
        || tracing::info!(text = ?"code:\n\n918273\n", "sent")
    ));
    assert!(!shown(|| tracing::info!(elapsed_secs = 0.918_273, "query")));
    assert!(!shown(|| tracing::info!(elapsed = "1.918273ms", "query")));
    assert!(!shown(|| tracing::info!(rows = 9_182_730, "query")));
}
