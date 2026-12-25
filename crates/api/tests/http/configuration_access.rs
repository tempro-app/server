//! Who gets to the configuration of a business, and what stands in front.

use axum::body::Body;
use axum::http::{Method, Request, header};
use serde_json::json;
use tempro_api::{BusinessStore, PanelStore, Protection, RateLimit, TrustedProxies};
use tempro_core::Role;
use uuid::Uuid;

use super::browser::Browser;
use super::common::support::Store;
use super::common::support::business::{business, configuration};
use super::common::support::panel::{OWNER, member};
use super::common::support::team::team;
use super::common::{ORIGIN, panel_router_protected, send};
use super::configuration::{
    Desk, changes, endpoints, holiday, new_holiday, service_body, staff_body,
};

/// Owners and admins manage; everybody else is told as little as before.
pub(super) async fn only_who_manages_the_business_gets_in<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store.clone()).await;
    let day_off = new_holiday(&mut desk).await;
    let before = configuration(&store, desk.tenant()).await;
    let version = format!("\"{}\"", before.version);
    let own = desk.slug.clone();

    // The same person in two other businesses.
    let mut others = Vec::new();
    for role in [None, Some(Role::Professional), Some(Role::Admin)] {
        let other = business(&store, 1).await;
        if let Some(role) = role {
            let same = OWNER;
            let member = member(other.fixture.tenant, same, role);
            store.add_member(member).await.expect("member");
        }
        others.push(other);
    }
    let slugs: Vec<_> = others
        .iter()
        .map(|other| other.settings.slug.as_str().to_owned())
        .collect();
    let snapshots = || async {
        let mut found = Vec::new();
        for other in &others[..2] {
            found.push(configuration(&store, other.fixture.tenant).await);
        }
        found
    };
    let theirs = snapshots().await;

    let mut stranger = Browser::new(&desk.panel.router);
    for (method, path, body) in endpoints(&desk, &day_off) {
        let context = format!("{method} {path}");
        for (slug, expected) in [
            ("nobody-here", (404, "business_not_found")),
            (&*slugs[0], (404, "business_not_found")),
            (&*slugs[1], (403, "forbidden")),
        ] {
            desk.slug = slug.to_owned();
            let refused = desk.try_change(&version, method.clone(), &path, body.clone());
            assert_eq!(refused.await.code(), expected, "{context}");
            // Also before anything else about the request is looked at.
            if method != Method::GET {
                let path = format!("businesses/{slug}/{path}");
                let bad = Some(json!({ "x": 1 }));
                let refused = desk.browser.send(method.clone(), &path, bad).await;
                assert_eq!(refused.code(), expected, "{context}");
            }
        }
        let path = format!("businesses/{own}/{path}");
        let headers = [("if-match", &*version)];
        let refused = stranger.send_with(method, &path, &headers, body).await;
        assert_eq!(refused.code(), (401, "not_signed_in"), "{context}");
    }
    assert_eq!(configuration(&store, desk.tenant()).await, before);
    assert_eq!(team(&store, desk.tenant()).await.members().len(), 1);
    assert_eq!(snapshots().await, theirs);

    desk.slug.clone_from(&slugs[2]);
    let added = desk
        .change(Method::POST, "services", Some(service_body()))
        .await;
    added.ok(201);
}

/// What belongs to another business is as unknown as what does not exist.
pub(super) async fn ids_of_another_business_are_unknown<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store.clone()).await;
    let own = desk.slug.clone();
    let other = business(&store, 1).await;
    let (service, staff) = (other.service.id.as_uuid(), other.fixture.id(0).as_uuid());
    let owner = OWNER;
    let admin = member(other.fixture.tenant, owner, Role::Admin);
    store.add_member(admin).await.expect("member");
    desk.slug = other.settings.slug.as_str().to_owned();
    let day_off = new_holiday(&mut desk).await;
    let theirs = configuration(&store, other.fixture.tenant).await;

    desk.slug = own;
    let before = configuration(&store, desk.tenant()).await;
    let nobody = Uuid::new_v4();
    let away = |staff: &str| {
        let mut body = holiday();
        body["staff_id"] = json!(staff);
        body
    };
    let (no_service, no_staff) = ((404, "service_not_found"), (404, "staff_not_found"));
    let no_day_off = (404, "day_off_not_found");
    let own_staff = desk.staff();
    for id in [service.to_string(), nobody.to_string(), "x".to_owned()] {
        let path = format!("services/{id}");
        let refused = desk.change(Method::PUT, &path, Some(service_body())).await;
        assert_eq!(refused.code(), no_service, "{id}");
    }
    for id in [service, nobody] {
        for (method, path) in [
            (Method::POST, "staff".to_owned()),
            (Method::PUT, format!("staff/{own_staff}")),
        ] {
            let refused = desk.change(method, &path, Some(staff_body(&[id]))).await;
            assert_eq!(refused.code(), no_service, "{id}");
        }
    }
    for id in [staff.to_string(), nobody.to_string(), "x".to_owned()] {
        let path = format!("staff/{id}");
        let refused = desk.change(Method::PUT, &path, Some(staff_body(&[]))).await;
        assert_eq!(refused.code(), no_staff, "{id}");
    }
    for id in [staff.to_string(), nobody.to_string()] {
        let refused = desk.change(Method::POST, "days-off", Some(away(&id))).await;
        assert_eq!(refused.code(), no_staff, "{id}");
    }
    for id in [day_off, nobody.to_string(), "x".to_owned()] {
        let path = format!("days-off/{id}");
        let refused = desk.change(Method::DELETE, &path, None).await;
        assert_eq!(refused.code(), no_day_off, "{id}");
    }
    assert_eq!(configuration(&store, desk.tenant()).await, before);
    assert_eq!(configuration(&store, other.fixture.tenant).await, theirs);
}

const JSON: (&str, &str) = ("content-type", "application/json");

/// The layers of the panel are in front of these endpoints too.
pub(super) async fn other_sites_and_large_bodies_are_stopped<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store.clone()).await;
    let day_off = new_holiday(&mut desk).await;
    let before = configuration(&store, desk.tenant()).await;
    let version = format!("\"{}\"", before.version);
    let cookies: Vec<_> = desk
        .browser
        .cookies
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect();
    let (cross, unknown) = ("cross_site_request", "unsupported_media_type");
    for (method, path, body) in changes(&desk, &day_off) {
        let body = body.map(|body| body.to_string()).unwrap_or_default();
        let large = format!("{{\"x\": \"{}\"}}", "x".repeat(16 * 1024));
        let too_large = (413, "payload_too_large");
        for (sent, body, expected) in [
            (&[JSON][..], &body, (403, cross)),
            (
                &[JSON, ("sec-fetch-site", "cross-site")],
                &body,
                (403, cross),
            ),
            (
                &[JSON, ("origin", "https://evil.example")],
                &body,
                (403, cross),
            ),
            (&[("origin", ORIGIN)], &body, (415, unknown)),
            (&[JSON, ("origin", ORIGIN)], &large, too_large),
        ] {
            if method == Method::DELETE && expected == too_large {
                // It has no body to read.
                continue;
            }
            let uri = format!("/v1/panel/businesses/{}/{path}", desk.slug);
            let mut request = Request::builder()
                .method(&method)
                .uri(uri)
                .header("if-match", &version)
                .header(header::COOKIE, cookies.join("; "));
            for (name, value) in sent {
                request = request.header(*name, *value);
            }
            let request = request.body(Body::from(body.clone())).expect("request");
            let reply = send(&desk.panel.router, request).await;
            assert_eq!(reply.code(), expected, "{method} {path} {sent:?}");
        }
    }
    assert_eq!(configuration(&store, desk.tenant()).await, before);
}

pub(super) async fn the_limit_of_each_address_covers_the_configuration<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let limit = RateLimit::new(2, 1).expect("limit");
    let protection = Protection::new(limit, limit, TrustedProxies::default());
    let (router, _) = panel_router_protected(store, protection);
    let mut browser = Browser::new(&router);
    let path = |rest: &str| format!("businesses/demo/{rest}");
    for expected in [401, 401, 429] {
        let reply = browser
            .send(Method::GET, &path("configuration"), None)
            .await;
        assert_eq!(reply.status.as_u16(), expected);
    }
    // One allowance for every change.
    for (method, rest, expected) in [
        (Method::POST, "services", 401),
        (Method::PUT, "hours", 401),
        (Method::DELETE, "days-off/1", 429),
        (Method::POST, "staff", 429),
    ] {
        let reply = browser.send(method, &path(rest), None).await;
        assert_eq!(reply.status.as_u16(), expected, "{rest}");
    }
}
