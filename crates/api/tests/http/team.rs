//! Managing the members of a business from its panel. That nobody else gets
//! in, and what a version is for, is tested for every endpoint in
//! `configuration` and `configuration_access`.

use axum::http::Method;
use serde_json::{Value, json};
use tempro_api::{BusinessStore, PanelStore};
use tempro_core::{Collection, NewMember, Role};
use uuid::Uuid;

use super::browser::Browser;
use super::common::Reply;
use super::common::support::business::business;
use super::common::support::panel::{OWNER, member};
use super::common::support::team::{ADMIN, PROFESSIONAL, team};
use super::common::support::{Store, add_staff};
use super::configuration::{Desk, staff_body};

const NEW: &str = "new@salon.example";

fn new_member(email: &str, role: &str) -> Value {
    json!({ "email": email, "role": role, "staff_id": null })
}

fn role(role: &str) -> Value {
    json!({ "role": role, "staff_id": null })
}

impl<S: Store + BusinessStore + PanelStore> Desk<S> {
    async fn members(&mut self) -> Value {
        let path = format!("businesses/{}/members", self.slug);
        self.browser.send(Method::GET, &path, None).await.ok(200)
    }

    /// Adds a member and returns their id.
    pub(super) async fn hire(&mut self, email: &str, role: &str) -> String {
        let body = Some(new_member(email, role));
        let added = self.change(Method::POST, "members", body).await.ok(201);
        added["id"].as_str().expect("id").to_owned()
    }

    /// Another browser at the same desk, of the member `email`.
    pub(super) async fn seat(&self, email: &str) -> Browser {
        let browser = Browser::new(&self.panel.router);
        self.panel.signed_in_as(email, browser).await
    }

    /// The same request by whoever has `browser`, based on what is stored.
    pub(super) async fn change_as(
        &mut self,
        browser: &mut Browser,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Reply {
        let version = self.version().await;
        let path = format!("businesses/{}/{path}", self.slug);
        let headers = [("if-match", &*version)];
        browser.send_with(method, &path, &headers, body).await
    }
}

pub(super) async fn the_owner_manages_the_members<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store).await;
    let (owner, staff) = (desk.panel.owner, desk.staff());
    let first = desk.members().await;
    let me = json!({ "id": owner, "email": OWNER, "role": "owner", "staff_id": null });
    assert_eq!(first, json!({ "version": 4, "members": [me] }));

    // Any case is the same email.
    let body = json!({ "email": " New@Salon.example ", "role": "professional", "staff_id": staff });
    let added = desk.change(Method::POST, "members", Some(body)).await;
    let added = added.ok(201);
    assert_eq!(added["version"], 5);
    let id = added["id"].as_str().expect("id").to_owned();
    let admin = desk.hire(ADMIN, "admin").await;
    let listed = desk.members().await;
    assert_eq!(listed["version"], desk.configuration().await["version"]);
    assert_eq!(
        listed["members"],
        json!([
            me,
            { "id": admin, "email": ADMIN, "role": "admin", "staff_id": null },
            { "id": id, "email": NEW, "role": "professional", "staff_id": staff },
        ])
    );

    let path = format!("members/{id}");
    let changed = desk.change(Method::PUT, &path, Some(role("admin"))).await;
    assert_eq!(changed.ok(200), json!({ "version": 7 }));
    // The owner works there too, as the professional that is free now.
    let own = json!({ "role": "owner", "staff_id": staff });
    let path = format!("members/{owner}");
    desk.change(Method::PUT, &path, Some(own)).await.ok(200);
    let path = format!("members/{admin}");
    let removed = desk.change(Method::DELETE, &path, None).await.ok(200);
    assert_eq!(removed, json!({ "version": 9 }));
    assert_eq!(
        desk.members().await["members"],
        json!([
            { "id": owner, "email": OWNER, "role": "owner", "staff_id": staff },
            { "id": id, "email": NEW, "role": "admin", "staff_id": null },
        ])
    );
    let session = desk.browser.session().await.ok(200);
    assert_eq!(session["businesses"][0]["staff_id"], json!(staff));

    // One who left the staff may still sign in.
    let mut away = staff_body(&[]);
    away["active"] = json!(false);
    let away = desk.change(Method::POST, "staff", Some(away)).await.ok(201);
    let link = json!({ "role": "professional", "staff_id": away["id"] });
    let path = format!("members/{id}");
    desk.change(Method::PUT, &path, Some(link)).await.ok(200);
}

/// Every role, on a member of every role, with every change there is.
pub(super) async fn each_role_changes_only_whom_it_may<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store).await;
    let owner = desk.panel.owner.to_string();
    desk.hire(ADMIN, "admin").await;
    desk.hire(PROFESSIONAL, "professional").await;
    let mut browsers = [
        desk.browser.clone(),
        desk.seat(ADMIN).await,
        desk.seat(PROFESSIONAL).await,
    ];
    let ids = {
        let listed = desk.members().await;
        [1, 2].map(|n: usize| listed["members"][n]["id"].as_str().expect("id").to_owned())
    };
    let [admin, professional] = ids;
    let (no, stays) = ((403, "forbidden"), (409, "owner_required"));
    let (fixed, ok) = ((422, "invalid_role"), (200, ""));
    let (post, put, delete) = (Method::POST, Method::PUT, Method::DELETE);
    // Who asks: the owner, the admin and the professional.
    for (method, target, given, expected) in [
        (&post, None, Some("owner"), [fixed, fixed, no]),
        (&post, None, Some("admin"), [(201, ""), no, no]),
        (
            &post,
            None,
            Some("professional"),
            [(201, ""), (201, ""), no],
        ),
        (&put, Some(&owner), Some("owner"), [ok, no, no]),
        (&put, Some(&owner), Some("admin"), [stays, no, no]),
        (&put, Some(&owner), Some("professional"), [stays, no, no]),
        (&put, Some(&admin), Some("owner"), [fixed, no, no]),
        (&put, Some(&admin), Some("admin"), [ok, no, no]),
        (&put, Some(&professional), Some("owner"), [fixed, fixed, no]),
        (
            &put,
            Some(&professional),
            Some("professional"),
            [ok, ok, no],
        ),
        (&delete, Some(&owner), None, [stays, no, no]),
    ] {
        for (n, (browser, expected)) in browsers.iter_mut().zip(expected).enumerate() {
            let path = target.map_or("members".to_owned(), |id| format!("members/{id}"));
            let body = given.map(|given| match target {
                None => new_member(&format!("{given}{n}@salon.example"), given),
                Some(_) => role(given),
            });
            let context = format!("{n}: {method} {target:?} {given:?}");
            let reply = desk.change_as(browser, method.clone(), &path, body).await;
            if expected.1.is_empty() {
                assert_eq!(reply.status.as_u16(), expected.0, "{context}");
            } else {
                assert_eq!(reply.code(), expected, "{context}");
            }
        }
    }
    // An admin neither names another one, nor removes one, nor steps down.
    let [_, by_admin, _] = &mut browsers;
    let (admin, professional) = (
        format!("members/{admin}"),
        format!("members/{professional}"),
    );
    for (method, path, body) in [
        (put.clone(), &professional, Some(role("admin"))),
        (put.clone(), &admin, Some(role("professional"))),
        (delete.clone(), &admin, None),
    ] {
        let refused = desk.change_as(by_admin, method, path, body).await;
        assert_eq!(refused.code(), no);
    }
    let removed = desk.change_as(by_admin, delete.clone(), &professional, None);
    removed.await.ok(200);
    desk.change(delete, &admin, None).await.ok(200);
}

pub(super) async fn invalid_changes_to_the_members_are_refused_with_their_reason<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store.clone()).await;
    let staff = desk.staff();
    let id = desk.hire(PROFESSIONAL, "professional").await;
    let link = json!({ "role": "professional", "staff_id": staff });
    let own = format!("members/{id}");
    desk.change(Method::PUT, &own, Some(link)).await.ok(200);
    let before = team(&store, desk.tenant()).await;

    let (bad, role_is) = ((422, "invalid_request"), (422, "invalid_role"));
    let mail = (422, "invalid_email");
    let member = |email: &str| (409, "already_member", new_member(email, "admin"));
    for (status, code, body) in [
        member(PROFESSIONAL),
        member("PRO@salon.example"),
        member(OWNER),
        (mail.0, mail.1, new_member("ana", "admin")),
        (mail.0, mail.1, new_member("", "admin")),
        (role_is.0, role_is.1, new_member(NEW, "owner")),
        (role_is.0, role_is.1, new_member(NEW, "Admin")),
        (role_is.0, role_is.1, new_member(NEW, "")),
        (bad.0, bad.1, json!({})),
        (bad.0, bad.1, json!({ "email": NEW, "role": "admin" })),
        (bad.0, bad.1, json!({ "email": NEW, "staff_id": null })),
        (bad.0, bad.1, json!({ "role": "admin", "staff_id": null })),
        (
            bad.0,
            bad.1,
            json!({ "email": NEW, "role": "admin", "staff_id": "x" }),
        ),
        (
            bad.0,
            bad.1,
            json!({ "email": NEW, "role": "admin", "staff_id": null, "id": id }),
        ),
        (
            409,
            "staff_already_linked",
            json!({ "email": NEW, "role": "professional", "staff_id": staff }),
        ),
    ] {
        let refused = desk.change(Method::POST, "members", Some(body.clone()));
        assert_eq!(refused.await.code(), (status, code), "{body}");
    }
    let owner = format!("members/{}", desk.panel.owner);
    for (path, body, expected) in [
        // The email is who the member is.
        (
            &own,
            json!({ "email": NEW, "role": "admin", "staff_id": null }),
            bad,
        ),
        // Without it nobody would notice that the link is gone.
        (&own, json!({ "role": "admin" }), bad),
        (&own, role("root"), role_is),
        (
            &owner,
            json!({ "role": "owner", "staff_id": staff }),
            (409, "staff_already_linked"),
        ),
    ] {
        let refused = desk.change(Method::PUT, path, Some(body.clone())).await;
        assert_eq!(refused.code(), expected, "{body}");
    }
    assert_eq!(team(&store, desk.tenant()).await, before);
}

/// The answers are those for what does not exist, and none tells that an email
/// belongs to another business.
pub(super) async fn members_and_professionals_of_another_business_are_unknown<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store.clone()).await;
    let other = business(&store, 1).await.fixture;
    let theirs = NewMember {
        staff: Some(other.id(0)),
        ..member(other.tenant, PROFESSIONAL, Role::Professional)
    };
    store.add_member(theirs.clone()).await.expect("member");
    let before = team(&store, other.tenant).await;
    // Registered by the operator and never configured: not shown either.
    let hidden = add_staff(&store, desk.tenant()).await.staff;
    let id = desk.hire(ADMIN, "admin").await;

    for unknown in [
        theirs.member.as_uuid().to_string(),
        Uuid::new_v4().to_string(),
        "x".to_owned(),
    ] {
        let path = format!("members/{unknown}");
        let put = desk.change(Method::PUT, &path, Some(role("admin"))).await;
        assert_eq!(put.code(), (404, "member_not_found"), "{unknown}");
        let delete = desk.change(Method::DELETE, &path, None).await;
        assert_eq!(delete.code(), (404, "member_not_found"), "{unknown}");
    }
    for staff in [other.id(0).as_uuid(), hidden.as_uuid(), Uuid::new_v4()] {
        let link = json!({ "role": "admin", "staff_id": staff });
        let path = format!("members/{id}");
        let put = desk.change(Method::PUT, &path, Some(link)).await;
        assert_eq!(put.code(), (404, "staff_not_found"));
        let add = json!({ "email": NEW, "role": "admin", "staff_id": staff });
        let add = desk.change(Method::POST, "members", Some(add)).await;
        assert_eq!(add.code(), (404, "staff_not_found"));
    }
    desk.hire(PROFESSIONAL, "professional").await;
    assert_eq!(team(&store, other.tenant).await, before);
}

/// One request is sent twice, and two different ones at the same time.
pub(super) async fn of_two_owners_at_once_one_has_to_look_again<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store.clone()).await;
    let version = desk.version().await;
    let path = format!("businesses/{}/members", desk.slug);
    let tasks: Vec<_> = (0..6)
        .map(|n| {
            let (mut browser, version) = (desk.browser.clone(), version.clone());
            let (path, email) = (path.clone(), format!("m{}@salon.example", n / 2));
            tokio::spawn(async move {
                let headers = [("if-match", &*version)];
                let body = Some(new_member(&email, "admin"));
                browser.send_with(Method::POST, &path, &headers, body).await
            })
        })
        .collect();
    let mut added = 0;
    for task in tasks {
        let reply = task.await.expect("task");
        if reply.status.as_u16() == 201 {
            added += 1;
        } else {
            assert_eq!(reply.code(), (412, "configuration_changed"));
        }
    }
    assert_eq!(added, 1);
    assert_eq!(team(&store, desk.tenant()).await.members().len(), 2);
}

pub(super) async fn a_business_has_a_limited_number_of_members<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store.clone()).await;
    for n in 1..Collection::Members.max() {
        let one = format!("m{n}@salon.example");
        let one = member(desk.tenant(), &one, Role::Professional);
        store.add_member(one).await.expect("member");
    }
    let body = Some(new_member(NEW, "admin"));
    let full = desk.change(Method::POST, "members", body).await;
    assert_eq!(full.code(), (409, "limit_reached"));
    let listed = desk.members().await;
    assert_eq!(listed["members"].as_array().expect("members").len(), 200);
}

pub(super) async fn a_change_of_role_takes_effect_at_once<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store).await;
    let id = desk.hire(ADMIN, "admin").await;
    let mut admin = desk.seat(ADMIN).await;
    let (path, own) = (
        format!("businesses/{}/members", desk.slug),
        format!("members/{id}"),
    );
    for (given, expected) in [("professional", 403), ("admin", 200), ("professional", 403)] {
        desk.change(Method::PUT, &own, Some(role(given)))
            .await
            .ok(200);
        let reply = admin.send(Method::GET, &path, None).await;
        assert_eq!(reply.status.as_u16(), expected, "{given}");
        let session = admin.session().await.ok(200);
        assert_eq!(session["businesses"][0]["role"], given);
    }
}

pub(super) async fn a_removed_member_is_out_at_once_and_stays_in_the_other_business<S>(store: S)
where
    S: Store + BusinessStore + PanelStore,
{
    let mut desk = Desk::new(store.clone()).await;
    let admin = desk.hire(ADMIN, "admin").await;
    let mut browser = desk.seat(ADMIN).await;
    let professional = desk.hire(PROFESSIONAL, "professional").await;
    let mut late = Browser::new(&desk.panel.router);
    let challenge = desk.panel.sent_to(PROFESSIONAL, &mut late).await;

    let other = business(&store, 1).await;
    let elsewhere = other.settings.slug.as_str();
    let same = member(other.fixture.tenant, ADMIN, Role::Admin);
    store.add_member(same).await.expect("elsewhere");
    for id in [admin, professional] {
        let path = format!("members/{id}");
        desk.change(Method::DELETE, &path, None).await.ok(200);
    }

    let here = format!("businesses/{}/members", desk.slug);
    let gone = browser.send(Method::GET, &here, None).await;
    assert_eq!(gone.code(), (404, "business_not_found"));
    let add = Some(new_member(NEW, "professional"));
    let gone = desk.change_as(&mut browser, Method::POST, "members", add);
    assert_eq!(gone.await.code(), (404, "business_not_found"));
    let there = format!("businesses/{elsewhere}/members");
    browser.send(Method::GET, &there, None).await.ok(200);

    // A member of nothing: the code that was on its way opens nothing.
    let refused = late.write(&challenge, "012345").await;
    assert_eq!(refused.code(), (422, "invalid_sign_in_code"));
}
