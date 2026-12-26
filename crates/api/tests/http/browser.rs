//! A browser at the panel, and a business whose owner signs in.

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, header};
use serde_json::{Value, json};
use tempro_api::{BusinessStore, PanelStore};
use tempro_core::{CodeToIssue, Role, SignInCode, SignInId, TenantId};
use uuid::Uuid;

use super::common::support::business::{Configured, business};
use super::common::support::panel::{OWNER, member};
use super::common::support::{Store, now};
use super::common::{Reply, TestClock, panel_router, send};

/// A browser with its cookies.
#[derive(Clone)]
pub(super) struct Browser {
    pub(super) router: Router,
    pub(super) cookies: Vec<(String, String)>,
}

impl Browser {
    pub(super) fn new(router: &Router) -> Self {
        Self {
            router: router.clone(),
            cookies: Vec::new(),
        }
    }

    /// Sends what a page of this server would, and keeps the cookies.
    pub(super) async fn send(&mut self, method: Method, path: &str, body: Option<Value>) -> Reply {
        self.send_with(method, path, &[], body).await
    }

    /// The same with more headers.
    pub(super) async fn send_with(
        &mut self,
        method: Method,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<Value>,
    ) -> Reply {
        let mut request = Request::builder()
            .method(&method)
            .uri(format!("/v1/panel/{path}"))
            .header("sec-fetch-site", "same-origin");
        if method != Method::GET {
            request = request.header(header::CONTENT_TYPE, "application/json");
        }
        for (name, value) in headers {
            request = request.header(*name, *value);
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

    pub(super) async fn post(&mut self, path: &str, body: Value) -> Reply {
        self.send(Method::POST, path, Some(body)).await
    }

    pub(super) async fn ask(&mut self, email: &str) -> Reply {
        self.post("sign-in/code", json!({ "email": email })).await
    }

    pub(super) async fn write(&mut self, challenge: &str, code: &str) -> Reply {
        let body = json!({ "challenge": challenge, "code": code });
        self.post("sign-in", body).await
    }

    pub(super) async fn session(&mut self) -> Reply {
        self.send(Method::GET, "session", None).await
    }

    pub(super) fn cookie(&self, name: &str) -> Option<&str> {
        let mut cookies = self.cookies.iter();
        let found = cookies.find(|(known, _)| known == name);
        found.map(|(_, value)| value.as_str())
    }
}

pub(super) const SESSION: &str = "__Host-tempro_session";
pub(super) const DEVICE: &str = "__Host-tempro_device";

pub(super) struct Panel<S> {
    pub(super) store: S,
    pub(super) router: Router,
    pub(super) clock: TestClock,
    pub(super) business: Configured,
    pub(super) owner: Uuid,
}

impl<S: Store + BusinessStore + PanelStore> Panel<S> {
    pub(super) async fn new(store: S) -> Self {
        let business = business(&store, 1).await;
        let owner = member(business.fixture.tenant, OWNER, Role::Owner);
        let id = owner.member.as_uuid();
        store.add_member(owner).await.expect("owner");
        let (router, clock) = panel_router(store.clone(), true, |panel| panel);
        Self {
            store,
            router,
            clock,
            business,
            owner: id,
        }
    }

    pub(super) fn tenant(&self) -> TenantId {
        self.business.fixture.tenant
    }

    /// Does the job of the worker: the code of the last request is now `code`.
    pub(super) async fn deliver(&self, code: &str) {
        self.deliver_to(OWNER, code).await;
    }

    async fn deliver_to(&self, address: &str, code: &str) {
        let mut jobs = self.store.stored_jobs(self.tenant()).await;
        jobs.retain(|job| job.kind == "panel.sign_in_code");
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
        assert_eq!(issued.expect("open").to.as_str(), address);
    }

    pub(super) async fn signed_in(&self, browser: Browser) -> Browser {
        self.signed_in_as(OWNER, browser).await
    }

    pub(super) async fn signed_in_as(&self, address: &str, mut browser: Browser) -> Browser {
        let challenge = self.sent_to(address, &mut browser).await;
        browser.write(&challenge, "012345").await.ok(200);
        browser
    }

    /// Sends the code `012345` to a member of this business.
    pub(super) async fn sent_to(&self, address: &str, browser: &mut Browser) -> String {
        let sent = browser.ask(address).await.ok(202);
        self.deliver_to(address, "012345").await;
        sent["challenge"].as_str().expect("challenge").to_owned()
    }
}
