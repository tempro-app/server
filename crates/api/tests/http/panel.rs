//! Signing in to the panel, the session and signing out.

use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, header};
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};
use tempro_api::{BusinessStore, PanelStore, Protection, PublicUrl, RateLimit, TrustedProxies};
use tempro_core::{
    CodeEmail, CodeOutcome, CodeRequest, CodeToIssue, MemberEmail, MemberStore, Membership,
    NewMember, OpenedSession, Role, SecretHash, SignIn, SignInCode, SignInId, SignInStore,
    StorageError, TenantId,
};
use uuid::Uuid;

use super::common::support::business::{Configured, business};
use super::common::support::panel::{OWNER, member};
use super::common::support::{Store, now};
use super::common::{ORIGIN, Reply, TestClock, panel_router, panel_router_over, send};

/// A browser with its cookies.
#[derive(Clone)]
struct Browser {
    router: Router,
    cookies: Vec<(String, String)>,
}

impl Browser {
    fn new(router: &Router) -> Self {
        Self {
            router: router.clone(),
            cookies: Vec::new(),
        }
    }

    /// Sends what a page of this server would, and keeps the cookies.
    async fn send(&mut self, method: Method, path: &str, body: Option<Value>) -> Reply {
        let mut request = Request::builder()
            .method(&method)
            .uri(format!("/v1/panel/{path}"))
            .header("sec-fetch-site", "same-origin");
        if method != Method::GET {
            request = request.header(header::CONTENT_TYPE, "application/json");
        }
        for (name, value) in &self.cookies {
            request = request.header(header::COOKIE, format!("{name}={value}"));
        }
        let body = body.map_or(Body::empty(), |body| Body::from(body.to_string()));
        let reply = send(&self.router, request.body(body).expect("request")).await;
        for cookie in reply.headers.get_all(header::SET_COOKIE) {
            let cookie = cookie.to_str().expect("cookie");
            for part in ["; Path=/;", "; HttpOnly;", "; SameSite=Strict"] {
                assert!(cookie.contains(part), "{cookie}");
            }
            let (pair, _) = cookie.split_once(';').expect("attributes");
            let (name, value) = pair.split_once('=').expect("value");
            self.cookies.retain(|(known, _)| known != name);
            if !value.is_empty() {
                self.cookies.push((name.to_owned(), value.to_owned()));
            }
        }
        reply
    }

    async fn post(&mut self, path: &str, body: Value) -> Reply {
        self.send(Method::POST, path, Some(body)).await
    }

    async fn ask(&mut self, email: &str) -> Reply {
        self.post("sign-in/code", json!({ "email": email })).await
    }

    async fn write(&mut self, challenge: &str, code: &str) -> Reply {
        let body = json!({ "challenge": challenge, "code": code });
        self.post("sign-in", body).await
    }

    async fn session(&mut self) -> Reply {
        self.send(Method::GET, "session", None).await
    }

    fn cookie(&self, name: &str) -> Option<&str> {
        let mut cookies = self.cookies.iter();
        let found = cookies.find(|(known, _)| known == name);
        found.map(|(_, value)| value.as_str())
    }
}

const SESSION: &str = "__Host-tempro_session";
const DEVICE: &str = "__Host-tempro_device";

struct Panel<S> {
    store: S,
    router: Router,
    clock: TestClock,
    business: Configured,
}

impl<S: Store + BusinessStore + PanelStore> Panel<S> {
    async fn new(store: S) -> Self {
        let business = business(&store, 1).await;
        let owner = member(business.fixture.tenant, OWNER, Role::Owner);
        store.add_member(owner).await.expect("owner");
        let (router, clock) = panel_router(store.clone(), true, |panel| panel);
        Self {
            store,
            router,
            clock,
            business,
        }
    }

    fn tenant(&self) -> TenantId {
        self.business.fixture.tenant
    }

    /// Does the job of the worker: the code of the last request is now `code`.
    async fn deliver(&self, code: &str) {
        let mut jobs = self.store.stored_jobs(self.tenant()).await;
        jobs.sort_by_key(|job| job.id);
        let payload: Value =
            serde_json::from_str(&jobs.last().expect("a job").payload).expect("JSON");
        let id = payload["sign_in_id"].as_str().expect("id");
        let issue = CodeToIssue {
            tenant: self.tenant(),
            request: SignInId::new(Uuid::parse_str(id).expect("uuid")),
            code: SignInCode::parse(code).expect("code"),
            now: now(),
        };
        let issued = self.store.issue_code(issue).await.expect("issue");
        assert_eq!(issued.expect("open").to.as_str(), OWNER);
    }

    async fn signed_in(&self, mut browser: Browser) -> Browser {
        let sent = browser.ask(OWNER).await.ok(202);
        self.deliver("012345").await;
        let challenge = sent["challenge"].as_str().expect("challenge");
        browser.write(challenge, "012345").await.ok(200);
        browser
    }
}

pub(super) async fn a_member_signs_in_and_out<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let panel = Panel::new(store).await;
    let mut browser = Browser::new(&panel.router);
    assert_eq!(browser.session().await.code(), (401, "not_signed_in"));

    let sent = browser.ask("Owner@Salon.example").await.ok(202);
    assert_eq!(sent["expires_at"], "2030-03-01T00:10:00Z");
    let challenge = sent["challenge"].as_str().expect("challenge");
    panel.deliver("012345").await;
    let wrong = browser.write(challenge, "543210").await;
    assert_eq!(wrong.code(), (422, "invalid_sign_in_code"));
    assert!(browser.cookies.is_empty());
    let session = browser.write(challenge, " 012345 ").await.ok(200);
    let slug = panel.business.settings.slug.as_str();
    assert_eq!(
        session,
        json!({
            "email": OWNER,
            "businesses": [
                { "slug": slug, "name": "Test barber", "role": "owner", "staff_id": null },
            ],
        })
    );
    assert_eq!(browser.session().await.ok(200), session);

    let mut thief = Browser::new(&panel.router);
    let again = thief.write(challenge, "012345").await;
    assert_eq!(again.code(), (422, "invalid_sign_in_code"));

    let mut copy = browser.clone();
    let out = browser.post("sign-out", json!({})).await.ok(200);
    assert_eq!(out, json!({ "signed_in": false }));
    assert_eq!(browser.cookie(SESSION), None);
    assert!(browser.cookie(DEVICE).is_some());
    assert_eq!(copy.session().await.code(), (401, "not_signed_in"));
    // Once more, without a session and without a body.
    browser.send(Method::POST, "sign-out", None).await.ok(200);
}

pub(super) async fn signing_in_always_makes_a_new_session<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let panel = Panel::new(store).await;
    let mut planted = Browser::new(&panel.router);
    let value = "a".repeat(64);
    planted.cookies.push((SESSION.to_owned(), value.clone()));
    let browser = panel.signed_in(planted).await;
    assert_ne!(browser.cookie(SESSION), Some(&*value));

    let mut before = browser.clone();
    let mut after = panel.signed_in(browser).await;
    assert_ne!(before.cookie(SESSION), after.cookie(SESSION));
    assert_ne!(before.cookie(DEVICE), after.cookie(DEVICE));
    after.session().await.ok(200);
    assert_eq!(before.session().await.code(), (401, "not_signed_in"));
}

pub(super) async fn signing_out_everywhere_ends_every_session<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let panel = Panel::new(store).await;
    let new = || Browser::new(&panel.router);
    let mut one = panel.signed_in(new()).await;
    let mut two = panel.signed_in(new()).await;
    let nobody = new().post("sign-out/everywhere", json!({})).await;
    assert_eq!(nobody.code(), (401, "not_signed_in"));
    two.session().await.ok(200);
    one.post("sign-out/everywhere", json!({})).await.ok(200);
    assert!(one.cookies.is_empty());
    assert_eq!(two.session().await.code(), (401, "not_signed_in"));
}

/// Status, body and limits do not tell a member from anybody else.
pub(super) async fn an_email_of_nobody_looks_like_that_of_a_member<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let panel = Panel::new(store).await;
    for email in [OWNER, "nobody@salon.example"] {
        let mut browser = Browser::new(&panel.router);
        for _ in 0..5 {
            let sent = browser.ask(email).await.ok(202);
            let fields: Vec<_> = sent.as_object().expect("object").keys().collect();
            assert_eq!(fields, ["challenge", "expires_at"]);
            let challenge = sent["challenge"].as_str().expect("challenge");
            assert_eq!(challenge.len(), 64);
            let guess = browser.write(challenge, "000000").await;
            assert_eq!(guess.code(), (422, "invalid_sign_in_code"));
        }
        let limited = browser.ask(email).await;
        assert_eq!(limited.code(), (429, "too_many_codes"));
        assert_eq!(limited.headers[header::RETRY_AFTER], "3600");
    }
}

/// Others used up the codes of the email: the cookie reaches the store.
pub(super) async fn a_known_browser_gets_a_code_when_others_do_not<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let panel = Panel::new(store).await;
    let mut known = panel.signed_in(Browser::new(&panel.router)).await;
    known.post("sign-out", json!({})).await.ok(200);
    let mut stranger = Browser::new(&panel.router);
    for _ in 0..4 {
        stranger.ask(OWNER).await.ok(202);
    }
    assert_eq!(stranger.ask(OWNER).await.code(), (429, "too_many_codes"));
    panel.signed_in(known).await;
}

pub(super) async fn the_wait_for_another_code_is_rounded_up<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let panel = Panel::new(store).await;
    let mut browser = Browser::new(&panel.router);
    for _ in 0..5 {
        browser.ask(OWNER).await.ok(202);
    }
    for (later, expected) in [(500, "3600"), (1_000, "3599"), (3_599_999, "1")] {
        panel.clock.set(now() + SignedDuration::from_millis(later));
        let limited = browser.ask(OWNER).await;
        assert_eq!(limited.code(), (429, "too_many_codes"));
        assert_eq!(limited.headers[header::RETRY_AFTER], expected, "{later}");
    }
}

/// Once the code is spent, the answer needs nothing else from the database.
pub(super) async fn signing_in_reads_nothing_after_the_commit<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let panel = Panel::new(store.clone()).await;
    let blind = Blind(store);
    let (router, _) = panel_router_over(panel.store.clone(), blind);
    let mut browser = Browser::new(&panel.router);
    let sent = browser.ask(OWNER).await.ok(202);
    panel.deliver("012345").await;
    browser.router = router;
    let challenge = sent["challenge"].as_str().expect("challenge");
    let session = browser.write(challenge, "012345").await.ok(200);
    assert_eq!(session["businesses"][0]["role"], "owner");
    browser.router = panel.router.clone();
    assert_eq!(browser.session().await.ok(200), session);
}

/// Signs in, and fails at every read.
#[derive(Clone)]
struct Blind<S>(S);

const LOST: StorageError = StorageError::Unavailable(String::new());

impl<S: SignInStore> SignInStore for Blind<S> {
    async fn sign_in(&self, request: SignIn) -> Result<Option<OpenedSession>, StorageError> {
        self.0.sign_in(request).await
    }

    async fn request_code(&self, _: CodeRequest) -> Result<CodeOutcome, StorageError> {
        Err(LOST)
    }

    async fn issue_code(&self, _: CodeToIssue) -> Result<Option<CodeEmail>, StorageError> {
        Err(LOST)
    }

    async fn find_session(
        &self,
        _: SecretHash,
        _: Timestamp,
    ) -> Result<Option<MemberEmail>, StorageError> {
        Err(LOST)
    }

    async fn sign_out(&self, _: SecretHash) -> Result<(), StorageError> {
        Err(LOST)
    }

    async fn sign_out_everywhere(&self, _: MemberEmail, _: Timestamp) -> Result<(), StorageError> {
        Err(LOST)
    }
}

impl<S: MemberStore> MemberStore for Blind<S> {
    async fn add_member(&self, _: NewMember) -> Result<(), StorageError> {
        Err(LOST)
    }

    async fn memberships(&self, _: MemberEmail) -> Result<Vec<Membership>, StorageError> {
        Err(LOST)
    }
}

pub(super) async fn a_session_ends_on_its_own<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let panel = Panel::new(store).await;
    let mut browser = panel.signed_in(Browser::new(&panel.router)).await;
    let mut at = async |days: i64| {
        let moment = now() + SignedDuration::from_hours(24 * days);
        panel.clock.set(moment);
        browser.session().await.status.as_u16()
    };
    assert_eq!(at(6).await, 200);
    assert_eq!(at(12).await, 200);
    assert_eq!(at(19).await, 401);
}

pub(super) async fn memberships_are_read_on_every_request<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let panel = Panel::new(store.clone()).await;
    let mut browser = panel.signed_in(Browser::new(&panel.router)).await;
    let other = business(&store, 1).await.fixture.tenant;
    let member = member(other, OWNER, Role::Professional);
    store.add_member(member).await.expect("member");
    let session = browser.session().await.ok(200);
    let roles: Vec<_> = session["businesses"]
        .as_array()
        .expect("businesses")
        .iter()
        .map(|business| business["role"].as_str().expect("role"))
        .collect();
    assert_eq!(roles.len(), 2);
    assert!(roles.contains(&"owner") && roles.contains(&"professional"));
}

const JSON: (&str, &str) = ("content-type", "application/json");

pub(super) async fn another_site_cannot_use_the_cookies<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let panel = Panel::new(store).await;
    let mut browser = panel.signed_in(Browser::new(&panel.router)).await;
    let cookies: Vec<_> = browser
        .cookies
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect();
    let (cross, unknown) = ("cross_site_request", "unsupported_media_type");
    for path in ["sign-in/code", "sign-in", "sign-out", "sign-out/everywhere"] {
        for (sent, expected) in [
            (&[JSON][..], (403, cross)),
            (&[JSON, ("sec-fetch-site", "cross-site")], (403, cross)),
            (&[JSON, ("sec-fetch-site", "same-site")], (403, cross)),
            (&[JSON, ("origin", "https://evil.example")], (403, cross)),
            (&[("sec-fetch-site", "same-origin")], (415, unknown)),
            (
                &[("origin", ORIGIN), ("content-type", "text/plain")],
                (415, unknown),
            ),
        ] {
            let mut request = Request::post(format!("/v1/panel/{path}"))
                .header(header::COOKIE, cookies.join("; "));
            for (name, value) in sent {
                request = request.header(*name, *value);
            }
            let request = request.body(Body::from("{}")).expect("request");
            let reply = send(&panel.router, request).await;
            assert_eq!(reply.code(), expected, "{path} {sent:?}");
        }
    }
    browser.session().await.ok(200);
}

pub(super) async fn invalid_bodies_of_the_panel_are_refused<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let panel = Panel::new(store).await;
    let mut browser = Browser::new(&panel.router);
    let challenge = "0f".repeat(32);
    for (path, body, expected) in [
        ("sign-in/code", json!({}), "invalid_request"),
        ("sign-in/code", json!({ "email": 1 }), "invalid_request"),
        (
            "sign-in/code",
            json!({ "email": OWNER, "x": 1 }),
            "invalid_request",
        ),
        ("sign-in/code", json!({ "email": "owner" }), "invalid_email"),
        ("sign-in", json!({ "code": "012345" }), "invalid_request"),
        (
            "sign-in",
            json!({ "challenge": "short", "code": "012345" }),
            "invalid_sign_in_code",
        ),
        (
            "sign-in",
            json!({ "challenge": challenge, "code": "12345" }),
            "invalid_sign_in_code",
        ),
        (
            "sign-in",
            json!({ "challenge": challenge, "code": "012345" }),
            "invalid_sign_in_code",
        ),
    ] {
        let reply = browser.post(path, body.clone()).await;
        assert_eq!(reply.code(), (422, expected), "{path} {body}");
    }
    let request = Request::post("/v1/panel/sign-in")
        .header(header::ORIGIN, ORIGIN)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{"));
    let reply = send(&panel.router, request.expect("request")).await;
    assert_eq!(reply.code(), (400, "malformed_json"));
}

pub(super) async fn without_a_mail_server_nobody_can_ask_for_a_code<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let (router, _) = panel_router(store, false, |panel| panel);
    let refused = Browser::new(&router).ask(OWNER).await;
    assert_eq!(refused.code(), (503, "sign_in_unavailable"));
}

pub(super) async fn the_panel_shares_the_limit_of_each_address<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let limit = RateLimit::new(2, 1).expect("limit");
    let protection = Protection::new(limit, limit, TrustedProxies::default());
    let (router, _) = super::common::panel_router_protected(store, protection);
    let mut browser = Browser::new(&router);
    for expected in [401, 401, 429] {
        assert_eq!(browser.session().await.status.as_u16(), expected);
    }
    for expected in [422, 422, 429] {
        let reply = browser.write("x", "y").await;
        assert_eq!(reply.status.as_u16(), expected);
    }
}

/// The time a member costs more is hidden behind the longer of two times.
pub(super) async fn every_request_for_a_code_takes_as_long<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let time = Duration::from_millis(400);
    let (router, _) = panel_router(store, true, |panel| panel.with_code_reply_time(time));
    let started = Instant::now();
    let mut browser = Browser::new(&router);
    browser.ask("nobody@salon.example").await.ok(202);
    assert!(started.elapsed() >= time);
}

/// Browsers do not agree on `Secure` cookies over plain HTTP on `localhost`.
pub(super) async fn a_local_server_without_tls_uses_plain_cookies<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut panel = Panel::new(store).await;
    let url = PublicUrl::parse("http://localhost:8080").expect("url");
    let more = |api: tempro_api::PanelApi<S>| api.with_public_url(url);
    (panel.router, panel.clock) = panel_router(panel.store.clone(), true, more);
    let mut browser = panel.signed_in(Browser::new(&panel.router)).await;
    let names: Vec<_> = browser.cookies.iter().map(|(name, _)| &**name).collect();
    assert_eq!(names, ["tempro_session", "tempro_device"]);
    browser.session().await.ok(200);
}
