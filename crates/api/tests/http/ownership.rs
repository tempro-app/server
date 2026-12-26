//! Transferring the ownership of a business from its panel.

use axum::body::Body;
use axum::http::{Method, Request, header};
use jiff::SignedDuration;
use serde_json::{Value, json};
use tempro_api::{BusinessStore, PanelStore};
use tempro_core::Role;
use uuid::Uuid;

use super::browser::Browser;
use super::common::support::business::business;
use super::common::support::panel::{OWNER, member};
use super::common::support::team::{ADMIN, PROFESSIONAL, team};
use super::common::support::{Store, mins, now};
use super::common::{Reply, panel_router, send};
use super::configuration::{Desk, service_body};

const TRANSFER: &str = "ownership-transfer";

/// A desk with an admin and a professional at theirs.
struct Office<S> {
    desk: Desk<S>,
    owner: Browser,
    admin: Browser,
    professional: Browser,
    admin_id: String,
    professional_id: String,
}

impl<S: Store + BusinessStore + PanelStore> Office<S> {
    async fn new(store: S) -> Self {
        let mut desk = Desk::new(store).await;
        let admin_id = desk.hire(ADMIN, "admin").await;
        let professional_id = desk.hire(PROFESSIONAL, "professional").await;
        Self {
            owner: desk.browser.clone(),
            admin: desk.seat(ADMIN).await,
            professional: desk.seat(PROFESSIONAL).await,
            desk,
            admin_id,
            professional_id,
        }
    }

    fn path(&self, rest: &str) -> String {
        format!("businesses/{}/{TRANSFER}{rest}", self.desk.slug)
    }

    /// The owner offers it, and it works.
    async fn offered(&mut self, to: &str, previous_owner: &str) -> String {
        let path = self.path("");
        let made = self.owner.post(&path, offer(to, previous_owner)).await;
        let made = made.ok(201);
        made["transfer"]["id"].as_str().expect("id").to_owned()
    }

    /// What each of the three sees: the owner, the admin and the professional.
    async fn seen(&mut self) -> [Value; 3] {
        let path = self.path("");
        let mut seen = Vec::new();
        for browser in [&mut self.owner, &mut self.admin, &mut self.professional] {
            let reply = browser.send(Method::GET, &path, None).await.ok(200);
            seen.push(reply["transfer"].clone());
        }
        seen.try_into().expect("three")
    }

    /// The kinds of the jobs about transfers.
    async fn jobs(&self) -> Vec<String> {
        let jobs = self.desk.panel.store.stored_jobs(self.desk.tenant()).await;
        let mut kinds: Vec<_> = jobs.into_iter().map(|job| job.kind).collect();
        kinds.retain(|kind| kind.starts_with("panel.ownership_"));
        kinds.sort_unstable();
        kinds
    }
}

fn offer(to: &str, previous_owner: &str) -> Value {
    json!({ "member_id": to, "previous_owner": previous_owner })
}

async fn accept(browser: &mut Browser, path: &str) -> Reply {
    browser.send(Method::POST, path, None).await
}

async fn role_of(browser: &mut Browser) -> Value {
    let session = browser.session().await.ok(200);
    session["businesses"][0]["role"].clone()
}

pub(super) async fn the_owner_offers_and_the_member_accepts<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut office = Office::new(store).await;
    assert_eq!(office.seen().await, [Value::Null, Value::Null, Value::Null]);
    let to = office.professional_id.clone();
    let made = office
        .owner
        .post(&office.path(""), offer(&to, "admin"))
        .await;
    let made = made.ok(201)["transfer"].clone();
    let expected = json!({
        "id": made["id"],
        "member_id": to,
        "email": PROFESSIONAL,
        "previous_owner": "admin",
        "requested_at": "2030-03-01T00:00:00Z",
        "expires_at": "2030-03-08T00:00:00Z",
    });
    assert_eq!(made, expected);
    // Not even an admin is told.
    let both = [made.clone(), Value::Null, made.clone()];
    assert_eq!(office.seen().await, both);
    assert_eq!(role_of(&mut office.professional).await, "professional");
    let invitations = ["panel.ownership_invitation", "panel.ownership_offer_notice"];
    assert_eq!(office.jobs().await, invitations);

    let stale = office.desk.version().await;
    let path = office.path(&format!("/{}/accept", made["id"].as_str().expect("id")));
    let done = accept(&mut office.professional, &path).await.ok(200);
    assert_eq!(done, json!({ "version": 7 }));
    assert_eq!(role_of(&mut office.professional).await, "owner");
    assert_eq!(role_of(&mut office.owner).await, "admin");
    assert_eq!(office.seen().await, [Value::Null, Value::Null, Value::Null]);
    assert_eq!(office.jobs().await.len(), 5);
    let again = accept(&mut office.professional, &path).await;
    assert_eq!(again.code(), (404, "transfer_not_found"));

    // Who had the panel open has to look again.
    let mut late = office.owner.clone();
    let path = format!("businesses/{}/services", office.desk.slug);
    let headers = [("if-match", &*stale)];
    let body = Some(service_body());
    let late = late.send_with(Method::POST, &path, &headers, body).await;
    assert_eq!(late.code(), (412, "configuration_changed"));
    // The previous owner still manages the business, but not its admins, and
    // cannot take it back.
    let own = json!({ "role": "admin", "staff_id": null });
    let admin = format!("members/{}", office.admin_id);
    let mut previous = office.owner.clone();
    let desk = &mut office.desk;
    let refused = desk.change_as(&mut previous, Method::PUT, &admin, Some(own.clone()));
    assert_eq!(refused.await.code(), (403, "forbidden"));
    let owner = format!("members/{}", office.professional_id);
    let refused = desk.change_as(&mut previous, Method::DELETE, &owner, None);
    assert_eq!(refused.await.code(), (403, "forbidden"));
    let mut new = office.professional.clone();
    let changed = desk.change_as(&mut new, Method::PUT, &admin, Some(own));
    changed.await.ok(200);
    let path = office.path("");
    let back = previous.post(&path, offer(&office.admin_id, "admin")).await;
    assert_eq!(back.code(), (403, "forbidden"));
}

pub(super) async fn an_owner_who_leaves_is_out_at_once<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut office = Office::new(store.clone()).await;
    let to = office.admin_id.clone();
    let id = office.offered(&to, "leaves").await;
    let path = office.path(&format!("/{id}/accept"));
    accept(&mut office.admin, &path).await.ok(200);
    let members = team(&store, office.desk.tenant()).await;
    let listed = members.members().iter().map(|m| (m.email.as_str(), m.role));
    let listed: Vec<_> = listed.collect();
    let expected = [(ADMIN, Role::Owner), (PROFESSIONAL, Role::Professional)];
    assert_eq!(listed, expected);
    let gone = office.owner.send(Method::GET, &office.path(""), None).await;
    assert_eq!(gone.code(), (404, "business_not_found"));
    let session = office.owner.session().await.ok(200);
    assert_eq!(session["businesses"], json!([]));
}

/// Every role, on an offer to the professional.
pub(super) async fn each_member_does_only_what_is_theirs<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut office = Office::new(store.clone()).await;
    let (admin, professional) = (office.admin_id.clone(), office.professional_id.clone());
    let forbidden = (403, "forbidden");
    let path = office.path("");
    for browser in [&mut office.admin, &mut office.professional] {
        for body in [offer(&admin, "admin"), json!({ "x": 1 })] {
            let refused = browser.post(&path, body).await;
            assert_eq!(refused.code(), forbidden);
        }
    }
    let id = office.offered(&professional, "admin").await;
    let before = team(&store, office.desk.tenant()).await;
    let (own, unseen) = (office.path(&format!("/{id}")), Uuid::new_v4());
    let missing = (404, "transfer_not_found");
    let accepting = format!("{own}/accept");
    let refused = accept(&mut office.owner, &accepting).await;
    assert_eq!(refused.code(), forbidden);
    // To the admin, it looks the same as one that never was.
    for path in [
        own.clone(),
        office.path(&format!("/{unseen}")),
        office.path("/x"),
    ] {
        let refused = office.admin.send(Method::DELETE, &path, None).await;
        assert_eq!(refused.code(), missing, "{path}");
        let refused = accept(&mut office.admin, &format!("{path}/accept")).await;
        assert_eq!(refused.code(), missing, "{path}");
    }
    for path in [office.path(&format!("/{unseen}")), office.path("/x")] {
        for browser in [&mut office.owner, &mut office.professional] {
            let refused = browser.send(Method::DELETE, &path, None).await;
            assert_eq!(refused.code(), missing, "{path}");
            let refused = accept(browser, &format!("{path}/accept")).await;
            assert_eq!(refused.code(), missing, "{path}");
        }
    }
    assert_eq!(team(&store, office.desk.tenant()).await, before);

    // The professional declines the first one, and the owner cancels another.
    for closes_it in [true, false] {
        let id = if closes_it {
            id.clone()
        } else {
            office.offered(&professional, "admin").await
        };
        let path = office.path(&format!("/{id}"));
        let browser = if closes_it {
            &mut office.professional
        } else {
            &mut office.owner
        };
        let closed = browser.send(Method::DELETE, &path, None).await.ok(200);
        assert_eq!(closed, json!({ "transfer": null }));
        let again = browser.send(Method::DELETE, &path, None).await;
        assert_eq!(again.code(), missing);
        let late = accept(&mut office.professional, &format!("{path}/accept")).await;
        assert_eq!(late.code(), missing);
    }
    assert_eq!(team(&store, office.desk.tenant()).await, before);
}

pub(super) async fn invalid_offers_are_refused_with_their_reason<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut office = Office::new(store.clone()).await;
    let elsewhere = business(&store, 1).await.fixture.tenant;
    let theirs = member(elsewhere, "far@salon.example", Role::Admin);
    let foreign = theirs.member.as_uuid().to_string();
    store.add_member(theirs).await.expect("elsewhere");
    let (admin, owner) = (office.admin_id.clone(), office.desk.panel.owner.to_string());
    let (path, bad) = (office.path(""), (422, "invalid_request"));
    let mut wide = offer(&admin, "admin");
    wide["reason"] = json!("rest");
    for (body, expected) in [
        (offer(&owner, "admin"), (409, "already_owner")),
        (offer(&foreign, "admin"), (404, "member_not_found")),
        (
            offer(&Uuid::new_v4().to_string(), "leaves"),
            (404, "member_not_found"),
        ),
        (offer("x", "admin"), bad),
        (offer(&admin, "owner"), bad),
        (offer(&admin, "Admin"), bad),
        (offer(&admin, ""), bad),
        (json!({ "member_id": admin }), bad),
        (json!({ "previous_owner": "admin" }), bad),
        (json!({ "member_id": admin, "previous_owner": null }), bad),
        (wide, bad),
        (json!([]), bad),
    ] {
        let refused = office.owner.post(&path, body.clone()).await;
        assert_eq!(refused.code(), expected, "{body}");
    }
    assert!(office.jobs().await.is_empty());
    let id = office.offered(&admin, "admin").await;
    let second = office.owner.post(&path, offer(&admin, "admin")).await;
    assert_eq!(second.code(), (409, "transfer_pending"));
    assert_eq!(office.seen().await[0]["id"], json!(id));
}

/// A session that somebody took from a browser some time ago is not enough.
pub(super) async fn offering_and_accepting_need_a_recent_sign_in<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut office = Office::new(store.clone()).await;
    let (path, to) = (office.path(""), office.admin_id.clone());
    let clock = office.desk.panel.clock.clone();
    let second = SignedDuration::from_secs(1);
    let again = (403, "recent_sign_in_required");

    clock.set(now() + mins(10) + second);
    let refused = office.owner.post(&path, offer(&to, "admin")).await;
    assert_eq!(refused.code(), again);
    // It is still good for everything else.
    office.owner.send(Method::GET, &path, None).await.ok(200);
    // Whoever may not offer it is not told to sign in again.
    let refused = office.admin.post(&path, offer(&to, "admin")).await;
    assert_eq!(refused.code(), (403, "forbidden"));
    assert_eq!(office.seen().await[0], Value::Null);

    clock.set(now() + mins(10));
    let id = office.offered(&to, "admin").await;
    let accepting = office.path(&format!("/{id}/accept"));
    clock.set(now() + mins(10) + second);
    let refused = accept(&mut office.admin, &accepting).await;
    assert_eq!(refused.code(), again);
    let other = accept(&mut office.professional, &accepting).await;
    assert_eq!(other.code(), (404, "transfer_not_found"));
    // Closing it needs nothing: the owner who sees the notice has no time.
    let closing = office.path(&format!("/{id}"));
    let closed = office.owner.send(Method::DELETE, &closing, None).await;
    closed.ok(200);

    clock.set(now() + mins(10));
    let id = office.offered(&to, "admin").await;
    let accepting = office.path(&format!("/{id}/accept"));
    accept(&mut office.admin, &accepting).await.ok(200);
}

/// The panel signs the member in again and repeats what it was asked for.
pub(super) async fn signing_in_again_is_recent_again<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut office = Office::new(store).await;
    let (path, to) = (office.path(""), office.admin_id.clone());
    let clock = office.desk.panel.clock.clone();
    clock.set(now() + mins(11));
    let refused = office.owner.post(&path, offer(&to, "admin")).await;
    assert_eq!(refused.code(), (403, "recent_sign_in_required"));
    let mut owner = office.owner.clone();
    owner = office.desk.panel.signed_in_as(OWNER, owner).await;
    owner.post(&path, offer(&to, "admin")).await.ok(201);
    office.owner = owner;
    assert_eq!(office.seen().await[1]["member_id"], json!(to));
}

pub(super) async fn an_offer_is_over_after_a_week_or_without_its_member<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut office = Office::new(store).await;
    let (path, to) = (office.path(""), office.professional_id.clone());
    let clock = office.desk.panel.clock.clone();
    let id = office.offered(&to, "admin").await;
    let week = SignedDuration::from_hours(7 * 24);
    // The sessions are used meanwhile, or they would end too.
    clock.set(now() + mins(60 * 24));
    for browser in [
        &mut office.owner,
        &mut office.admin,
        &mut office.professional,
    ] {
        browser.session().await.ok(200);
    }
    clock.set(now() + week - SignedDuration::from_secs(1));
    assert_eq!(office.seen().await[2]["id"], json!(id));
    clock.set(now() + week);
    assert_eq!(office.seen().await, [Value::Null, Value::Null, Value::Null]);
    let missing = (404, "transfer_not_found");
    let own = office.path(&format!("/{id}"));
    let late = accept(&mut office.professional, &format!("{own}/accept")).await;
    assert_eq!(late.code(), missing);
    let late = office.owner.send(Method::DELETE, &own, None).await;
    assert_eq!(late.code(), missing);

    clock.set(now());
    let member = format!("members/{to}");
    office
        .desk
        .change(Method::DELETE, &member, None)
        .await
        .ok(200);
    assert_eq!(
        office.owner.send(Method::GET, &path, None).await.ok(200),
        json!({ "transfer": null })
    );
    let gone = accept(&mut office.professional, &format!("{own}/accept")).await;
    assert_eq!(gone.code(), (404, "business_not_found"));
    let admin = office.admin_id.clone();
    office.offered(&admin, "admin").await;
}

pub(super) async fn strangers_and_other_sites_get_no_further_than_elsewhere<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut office = Office::new(store.clone()).await;
    let to = office.professional_id.clone();
    let id = office.offered(&to, "admin").await;
    let other = business(&store, 1).await;
    let theirs = other.settings.slug.as_str().to_owned();
    let own = office.desk.slug.clone();
    let mut stranger = Browser::new(&office.desk.panel.router);
    let cookie = office.owner.cookies.iter();
    let cookie: Vec<_> = cookie
        .map(|(name, value)| format!("{name}={value}"))
        .collect();
    for (method, rest) in [
        (Method::GET, String::new()),
        (Method::POST, String::new()),
        (Method::DELETE, format!("/{id}")),
        (Method::POST, format!("/{id}/accept")),
    ] {
        let context = format!("{method} {rest}");
        let bad = (method != Method::GET).then(|| json!({ "x": 1 }));
        let path = |slug: &str| format!("businesses/{slug}/{TRANSFER}{rest}");
        let refused = stranger
            .send(method.clone(), &path(&own), bad.clone())
            .await;
        assert_eq!(refused.code(), (401, "not_signed_in"), "{context}");
        for slug in [&*theirs, "nobody-here"] {
            let path = path(slug);
            let refused = office.owner.send(method.clone(), &path, bad.clone());
            assert_eq!(
                refused.await.code(),
                (404, "business_not_found"),
                "{context}"
            );
        }
        if method == Method::GET {
            continue;
        }
        for (site, kind, expected) in [
            (
                "cross-site",
                "application/json",
                (403, "cross_site_request"),
            ),
            ("same-origin", "text/plain", (415, "unsupported_media_type")),
        ] {
            let request = Request::builder()
                .method(&method)
                .uri(format!("/v1/panel/{}", path(&own)))
                .header("sec-fetch-site", site)
                .header(header::CONTENT_TYPE, kind)
                .header(header::COOKIE, cookie.join("; "))
                .body(Body::from("{}"));
            let refused = send(&office.desk.panel.router, request.expect("request")).await;
            assert_eq!(refused.code(), expected, "{context}");
        }
    }
    assert_eq!(office.seen().await[0]["id"], json!(id));
}

/// It works all the same, and leaves nothing for a worker that is not there.
pub(super) async fn a_server_without_emails_transfers_in_silence<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut office = Office::new(store.clone()).await;
    let (silent, _) = panel_router(store.clone(), false, |panel| panel);
    office.owner.router = silent.clone();
    office.admin.router = silent;
    let to = office.admin_id.clone();
    let id = office.offered(&to, "admin").await;
    let path = office.path(&format!("/{id}/accept"));
    accept(&mut office.admin, &path).await.ok(200);
    assert!(office.jobs().await.is_empty());
    assert_eq!(store.transfer_rows(office.desk.tenant()).await, (0, 0));
}

/// Two tabs of the recipient, and the owner who regrets it.
pub(super) async fn of_all_who_decide_at_once_one_does<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut office = Office::new(store.clone()).await;
    let to = office.admin_id.clone();
    let id = office.offered(&to, "admin").await;
    let own = office.path(&format!("/{id}"));
    let tasks = [
        (office.admin.clone(), Method::POST, format!("{own}/accept")),
        (office.admin.clone(), Method::POST, format!("{own}/accept")),
        (office.owner.clone(), Method::DELETE, own.clone()),
        (office.admin.clone(), Method::DELETE, own),
    ]
    .map(|(mut browser, method, path)| {
        tokio::spawn(async move { browser.send(method, &path, None).await })
    });
    let mut done = 0;
    for task in tasks {
        let reply = task.await.expect("task");
        if reply.status.as_u16() == 200 {
            done += 1;
        } else {
            assert_eq!(reply.code(), (404, "transfer_not_found"));
        }
    }
    assert_eq!(done, 1);
    let members = team(&store, office.desk.tenant()).await;
    let owners = members.members().iter().filter(|m| m.role == Role::Owner);
    assert_eq!(owners.count(), 1);
}
