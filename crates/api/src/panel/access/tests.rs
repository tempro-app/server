use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use axum::extract::Path;
use axum::http::{Request, header};
use axum::routing::get;
use http_body_util::BodyExt as _;
use jiff::Timestamp;
use tempro_core::{
    Clock, CodeEmail, CodeOutcome, CodeRequest, CodeToIssue, Configuration, ConfigurationChange,
    ConfigurationSaved, ConfigurationStore, DisplayName, Entropy, EntropyError, MemberStore,
    NewMember, OpenedSession, Role, SecretHash, SessionToken, SettingsChange, SignIn, SignInStore,
    Slug, StorageError, Team, TeamChange, TenantId, UserId,
};
use tower::ServiceExt as _;
use uuid::Uuid;

use super::*;
use crate::{Protection, RateLimit, TrustedProxies};
use tempro_core::{
    AcceptOwnership, ForgetTransfer, HandOverOwnership, MemberEmail, OfferOwnership, OpenTransfer,
    OwnershipNotice, OwnershipNoticeRequest, OwnershipStore, TransferId,
};

/// One session, and the memberships of its email.
#[derive(Clone)]
struct Store(Arc<Mutex<Vec<Membership>>>);

fn token() -> SessionToken {
    SessionToken::from_random([7; 32])
}

impl SignInStore for Store {
    async fn find_session(
        &self,
        session: SecretHash,
        _: Timestamp,
    ) -> Result<Option<LiveSession>, StorageError> {
        let email = MemberEmail::new("ana@salon.example").expect("email");
        let created = Timestamp::UNIX_EPOCH;
        Ok((session == token().hash()).then_some(LiveSession { email, created }))
    }

    async fn request_code(&self, _: CodeRequest) -> Result<CodeOutcome, StorageError> {
        unreachable!("not in these tests")
    }

    async fn issue_code(&self, _: CodeToIssue) -> Result<Option<CodeEmail>, StorageError> {
        unreachable!("not in these tests")
    }

    async fn sign_in(&self, _: SignIn) -> Result<Option<OpenedSession>, StorageError> {
        unreachable!("not in these tests")
    }

    async fn sign_out(&self, _: SecretHash) -> Result<(), StorageError> {
        unreachable!("not in these tests")
    }

    async fn sign_out_everywhere(&self, _: MemberEmail, _: Timestamp) -> Result<(), StorageError> {
        unreachable!("not in these tests")
    }
}

impl MemberStore for Store {
    async fn add_member(&self, _: NewMember) -> Result<(), StorageError> {
        unreachable!("not in these tests")
    }

    async fn memberships(&self, _: MemberEmail) -> Result<Vec<Membership>, StorageError> {
        Ok(self.0.lock().expect("memberships").clone())
    }

    async fn load_team(&self, _: TenantId) -> Result<Option<Team>, StorageError> {
        unreachable!("not in these tests")
    }

    async fn change_team(
        &self,
        _: TenantId,
        _: UserId,
        _: u64,
        _: TeamChange,
    ) -> Result<ConfigurationSaved, StorageError> {
        unreachable!("not in these tests")
    }
}

impl OwnershipStore for Store {
    async fn find_transfer(
        &self,
        _: TenantId,
        _: UserId,
        _: Timestamp,
    ) -> Result<Option<OpenTransfer>, StorageError> {
        unreachable!("not in these tests")
    }

    async fn offer_ownership(&self, _: OfferOwnership) -> Result<OpenTransfer, StorageError> {
        unreachable!("not in these tests")
    }

    async fn close_transfer(
        &self,
        _: TenantId,
        _: UserId,
        _: TransferId,
        _: Timestamp,
    ) -> Result<(), StorageError> {
        unreachable!("not in these tests")
    }

    async fn accept_ownership(
        &self,
        _: AcceptOwnership,
    ) -> Result<ConfigurationSaved, StorageError> {
        unreachable!("not in these tests")
    }

    async fn hand_over_ownership(&self, _: HandOverOwnership) -> Result<(), StorageError> {
        unreachable!("not in these tests")
    }

    async fn ownership_notice(
        &self,
        _: OwnershipNoticeRequest,
    ) -> Result<Option<OwnershipNotice>, StorageError> {
        unreachable!("not in these tests")
    }

    async fn forget_transfer(&self, _: ForgetTransfer) -> Result<Option<Timestamp>, StorageError> {
        unreachable!("not in these tests")
    }
}

impl ConfigurationStore for Store {
    async fn load_configuration(&self, _: TenantId) -> Result<Option<Configuration>, StorageError> {
        unreachable!("not in these tests")
    }

    async fn change_configuration(
        &self,
        _: TenantId,
        _: u64,
        _: ConfigurationChange,
    ) -> Result<ConfigurationSaved, StorageError> {
        unreachable!("not in these tests")
    }

    async fn change_settings(
        &self,
        _: TenantId,
        _: UserId,
        _: u64,
        _: SettingsChange,
    ) -> Result<ConfigurationSaved, StorageError> {
        unreachable!("not in these tests")
    }
}

struct World;

impl Clock for World {
    fn now(&self) -> Timestamp {
        Timestamp::UNIX_EPOCH
    }
}

impl Entropy for World {
    fn random(&self) -> Result<[u8; 32], EntropyError> {
        Err(EntropyError)
    }
}

const OWN: StaffId = StaffId::new(Uuid::from_u128(1));
const OTHER: StaffId = StaffId::new(Uuid::from_u128(2));

fn membership(slug: &str, role: Role) -> Membership {
    Membership {
        tenant: TenantId::new(Uuid::from_u128(3)),
        member: UserId::new(Uuid::from_u128(4)),
        role,
        staff: Some(OWN),
        slug: Slug::new(slug).expect("slug"),
        business: DisplayName::new("Salon").expect("name"),
    }
}

async fn needs(acting: Acting, Path((_, what)): Path<(String, String)>) -> Result<(), ApiError> {
    assert_eq!(acting.signed_in, Timestamp::UNIX_EPOCH);
    match what.as_str() {
        "own" => acting.require_agenda_of(OWN),
        "other" => acting.require_agenda_of(OTHER),
        "transfer" => acting.require(Permission::OfferOwnership),
        "manage" => acting.require(Permission::ManageBusiness),
        _ => acting.require(Permission::NameAdmins),
    }
}

/// Endpoints as the next ones will be, behind the same layers.
fn router(store: &Store) -> Router {
    let plenty = RateLimit::new(1_000, 1_000).expect("limit");
    let protection = Protection::new(plenty, plenty, TrustedProxies::default());
    let api = PanelApi::new(store.clone(), Arc::new(World), Arc::new(World), protection);
    let path = "/v1/panel/businesses/{slug}/{what}";
    super::super::protected(Router::new().route(path, get(needs)), api)
}

async fn status(router: &Router, slug: &str, what: &str, session: Option<&SessionToken>) -> u16 {
    let mut request = Request::get(format!("/v1/panel/businesses/{slug}/{what}"));
    if let Some(session) = session {
        let cookie = format!("__Host-tempro_session={}", session.reveal());
        request = request.header(header::COOKIE, cookie);
    }
    let request = request.body(Body::empty()).expect("request");
    let response = router.clone().oneshot(request).await.expect("infallible");
    assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
    let status = response.status().as_u16();
    let body = response.into_body().collect().await.expect("body");
    let body = String::from_utf8(body.to_bytes().to_vec()).expect("text");
    let code = match status {
        200 => "",
        401 => "not_signed_in",
        403 => "forbidden",
        _ => "business_not_found",
    };
    assert!(body.contains(code), "{status}: {body}");
    status
}

/// Every role against everything an endpoint can ask for.
#[tokio::test]
async fn each_role_gets_exactly_what_it_may_do() {
    for (role, expected) in [
        (Role::Owner, [200; 5]),
        (Role::Admin, [200, 200, 200, 403, 403]),
        (Role::Professional, [200, 403, 403, 403, 403]),
    ] {
        let store = Store(Arc::new(Mutex::new(vec![membership("salon", role)])));
        let router = router(&store);
        for (what, expected) in ["own", "other", "manage", "admins", "transfer"]
            .iter()
            .zip(expected)
        {
            let found = status(&router, "salon", what, Some(&token())).await;
            assert_eq!(found, expected, "{role:?} {what}");
        }
    }
}

#[tokio::test]
async fn a_business_of_somebody_else_looks_like_none() {
    let store = Store(Arc::new(Mutex::new(vec![
        membership("first", Role::Professional),
        membership("second", Role::Owner),
    ])));
    let router = router(&store);
    let session = token();
    for (slug, expected) in [
        ("first", 403),
        ("second", 200),
        ("another", 404),
        ("Not%20a%20slug", 404),
        ("%FF", 404),
    ] {
        let found = status(&router, slug, "manage", Some(&session)).await;
        assert_eq!(found, expected, "{slug}");
    }
}

#[tokio::test]
async fn a_change_of_role_or_a_removal_counts_at_once() {
    let store = Store(Arc::new(Mutex::new(vec![membership("salon", Role::Owner)])));
    let router = router(&store);
    let session = token();
    assert_eq!(
        status(&router, "salon", "manage", Some(&session)).await,
        200
    );
    store.0.lock().expect("memberships")[0].role = Role::Professional;
    assert_eq!(
        status(&router, "salon", "manage", Some(&session)).await,
        403
    );
    store.0.lock().expect("memberships").clear();
    assert_eq!(
        status(&router, "salon", "manage", Some(&session)).await,
        404
    );
}

#[tokio::test]
async fn without_a_session_nothing_is_told_about_a_business() {
    let store = Store(Arc::new(Mutex::new(vec![membership("salon", Role::Owner)])));
    let router = router(&store);
    let wrong = SessionToken::from_random([8; 32]);
    for session in [None, Some(&wrong)] {
        for slug in ["salon", "another"] {
            assert_eq!(status(&router, slug, "own", session).await, 401);
        }
    }
}
