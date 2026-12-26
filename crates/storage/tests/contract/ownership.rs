//! Transferring the ownership of a business, from its panel and by the
//! operator.

use jiff::{SignedDuration, Timestamp};
use tempro_core::{
    Collection, LimitError, NewMember, OpenTransfer, OwnershipError, PreviousOwner, Role, StaffId,
    StorageError, Team, TeamChange, TeamError, TenantId, TransferId, UserId,
};
use uuid::Uuid;

use super::ownership_races::owners;
use super::support::business::business;
use super::support::ownership::{accepts, hands_over, offers, offers_and_leaves};
use super::support::panel::{OWNER, email, hours, member};
use super::support::team::{ADMIN, PROFESSIONAL, adds, change_team, replaces, staffed, team};
use super::support::{Store, fixture, mins, now};

pub(super) const NEW: &str = "new@salon.example";
pub(super) const WEEK: SignedDuration = SignedDuration::from_hours(7 * 24);

pub(super) fn refused<T>(error: OwnershipError) -> Result<T, StorageError> {
    Err(StorageError::Ownership(error))
}

fn roles(team: &Team) -> Vec<(&str, Role, Option<StaffId>)> {
    let members = team.members().iter();
    members
        .map(|m| (m.email.as_str(), m.role, m.staff))
        .collect()
}

/// The kinds of the jobs of the tenant, sorted.
async fn kinds<S: Store>(store: &S, tenant: TenantId) -> Vec<String> {
    let jobs = store.stored_jobs(tenant).await;
    let mut kinds: Vec<_> = jobs.into_iter().map(|job| job.kind).collect();
    kinds.sort_unstable();
    kinds
}

pub(super) async fn seen<S: Store>(
    store: &S,
    tenant: TenantId,
    member: UserId,
    now: Timestamp,
) -> Option<TransferId> {
    let found = store.find_transfer(tenant, member, now).await;
    found.expect("find").map(|open| open.offer.id)
}

pub(super) async fn an_offer_changes_nothing_but_is_there_for_both<S: Store>(store: S) {
    let s = staffed(&store, 0).await;
    let other = staffed(&store, 0).await;
    let before = team(&store, s.tenant).await;
    // What is stored are whole seconds, and that is what is returned.
    let later = now() + SignedDuration::from_millis(700);
    let request = offers_and_leaves(&s, s.professional, later);
    let made = store.offer_ownership(request.clone()).await.expect("offer");
    let expected = OpenTransfer {
        offer: request.offer,
        recipient: email(PROFESSIONAL),
    };
    assert_eq!(made, expected);
    assert_eq!(made.offer.requested, now());
    for party in [s.owner, s.professional] {
        let found = store.find_transfer(s.tenant, party, later).await;
        assert_eq!(found, Ok(Some(expected.clone())));
    }
    assert_eq!(seen(&store, s.tenant, s.admin, later).await, None);
    assert_eq!(seen(&store, other.tenant, s.owner, later).await, None);
    assert_eq!(seen(&store, s.tenant, s.owner, now() + WEEK).await, None);
    // Not even the version: whoever edits meanwhile loses nothing.
    assert_eq!(team(&store, s.tenant).await, before);
    assert_eq!(store.transfer_rows(s.tenant).await, (1, 0));
    let expected = ["panel.ownership_invitation", "panel.ownership_offer_notice"];
    assert_eq!(kinds(&store, s.tenant).await, expected);
}

pub(super) async fn accepting_makes_the_recipient_the_only_owner<S: Store>(store: S) {
    for leaves in [false, true] {
        let s = staffed(&store, 2).await;
        let other = staffed(&store, 0).await;
        let theirs = team(&store, other.tenant).await;
        // Both keep being the professional they are.
        let (first, second) = (s.business.fixture.id(0), s.business.fixture.id(1));
        for change in [
            replaces(s.owner, Role::Owner, Some(first)),
            replaces(s.professional, Role::Professional, Some(second)),
        ] {
            let linked = change_team(&store, s.tenant, s.owner, change).await;
            linked.expect("link");
        }
        let bookings = store.config_version(s.tenant, first).await;
        let request = if leaves {
            offers_and_leaves(&s, s.professional, now())
        } else {
            offers(&s, s.professional, now())
        };
        let id = request.offer.id;
        store.offer_ownership(request).await.expect("offer");
        let before = team(&store, s.tenant).await.version();
        let accept = accepts(s.tenant, s.professional, id, now() + mins(5));
        let saved = store
            .accept_ownership(accept.clone())
            .await
            .expect("accept");
        assert_eq!(
            (saved.version, saved.affected_appointments),
            (before + 1, 0)
        );
        let after = team(&store, s.tenant).await;
        assert_eq!(after.version(), before + 1);
        let expected = [
            (PROFESSIONAL, Role::Owner, Some(second)),
            (ADMIN, Role::Admin, None),
            (OWNER, Role::Admin, Some(first)),
        ];
        assert_eq!(roles(&after), expected[..if leaves { 2 } else { 3 }]);
        assert_eq!(store.config_version(s.tenant, first).await, bookings);
        assert_eq!(team(&store, other.tenant).await, theirs);

        // It is done once.
        assert_eq!(store.transfer_rows(s.tenant).await, (0, 1));
        let again = store.accept_ownership(accept).await;
        assert_eq!(again, refused(OwnershipError::UnknownTransfer));
        for party in [s.owner, s.professional] {
            assert_eq!(seen(&store, s.tenant, party, now()).await, None);
        }
        let expected = [
            "panel.ownership_forget",
            "panel.ownership_invitation",
            "panel.ownership_new_owner",
            "panel.ownership_offer_notice",
            "panel.ownership_previous_owner",
        ];
        assert_eq!(kinds(&store, s.tenant).await, expected);
    }
}

pub(super) async fn the_previous_owner_only_has_the_rights_that_are_left<S: Store>(store: S) {
    let s = staffed(&store, 0).await;
    let request = offers(&s, s.admin, now());
    let id = request.offer.id;
    store.offer_ownership(request).await.expect("offer");
    let accept = accepts(s.tenant, s.admin, id, now());
    store.accept_ownership(accept).await.expect("accept");

    // An admin like any other one.
    let forbidden = Err(StorageError::Team(TeamError::Forbidden));
    for change in [
        TeamChange::Remove(s.admin),
        replaces(s.admin, Role::Admin, None),
        replaces(s.professional, Role::Admin, None),
        adds(NEW, Role::Admin, None),
    ] {
        let tried = change_team(&store, s.tenant, s.owner, change.clone()).await;
        assert_eq!(tried, forbidden, "{change:?}");
    }
    let back = store
        .offer_ownership(offers(&s, s.professional, now()))
        .await;
    assert_eq!(back, refused(OwnershipError::Forbidden));
    let add = adds(NEW, Role::Professional, None);
    let added = change_team(&store, s.tenant, s.owner, add).await;
    added.expect("an admin adds professionals");
    // And the new owner has all of them.
    let remove = TeamChange::Remove(s.owner);
    let removed = change_team(&store, s.tenant, s.admin, remove).await;
    removed.expect("the owner removes admins");
    let gone = store
        .offer_ownership(offers(&s, s.professional, now()))
        .await;
    assert_eq!(gone, refused(OwnershipError::NotAMember));
}

pub(super) async fn a_refused_transfer_writes_nothing<S: Store>(store: S) {
    use OwnershipError::{
        AlreadyOffered, AlreadyOwner, Forbidden, SignInNotRecent, UnknownMember, UnknownTransfer,
    };
    let s = staffed(&store, 0).await;
    let other = staffed(&store, 0).await;
    let stale = now() - mins(11);
    let mut old = offers(&s, s.admin, now());
    old.signed_in = stale;
    let mut by_admin = offers(&s, s.professional, now());
    by_admin.offer.owner = s.admin;
    for (request, error) in [
        (old, SignInNotRecent),
        (by_admin, Forbidden),
        (offers(&s, s.owner, now()), AlreadyOwner),
        // Of another business.
        (offers(&s, other.admin, now()), UnknownMember),
    ] {
        assert_eq!(store.offer_ownership(request).await, refused(error));
    }
    assert_eq!(store.transfer_rows(s.tenant).await, (0, 0));
    assert!(store.stored_jobs(s.tenant).await.is_empty());

    let request = offers(&s, s.professional, now());
    let id = request.offer.id;
    store.offer_ownership(request).await.expect("offer");
    let before = team(&store, s.tenant).await;
    let second = store.offer_ownership(offers(&s, s.admin, now())).await;
    assert_eq!(second, refused(AlreadyOffered));
    let mut old = accepts(s.tenant, s.professional, id, now());
    old.signed_in = stale;
    let unseen = TransferId::new(Uuid::new_v4());
    for (request, error) in [
        (old, SignInNotRecent),
        (accepts(s.tenant, s.owner, id, now()), Forbidden),
        (accepts(s.tenant, s.admin, id, now()), UnknownTransfer),
        (
            accepts(s.tenant, s.professional, unseen, now()),
            UnknownTransfer,
        ),
        (
            accepts(s.tenant, s.professional, id, now() + WEEK),
            UnknownTransfer,
        ),
        (
            accepts(other.tenant, other.professional, id, now()),
            UnknownTransfer,
        ),
    ] {
        assert_eq!(store.accept_ownership(request).await, refused(error));
    }
    for (tenant, actor, id) in [
        (s.tenant, s.admin, id),
        (s.tenant, s.owner, unseen),
        (other.tenant, other.owner, id),
    ] {
        let closed = store.close_transfer(tenant, actor, id, now()).await;
        assert_eq!(closed, refused(UnknownTransfer));
    }
    assert_eq!(team(&store, s.tenant).await, before);
    assert_eq!(store.transfer_rows(s.tenant).await, (1, 0));
    assert_eq!(store.stored_jobs(s.tenant).await.len(), 2);

    // Nobody can own a business that has no settings.
    let bare = fixture(&store, 0).await.tenant;
    assert_eq!(seen(&store, bare, s.owner, now()).await, None);
    let nowhere = hands_over(bare, NEW, PreviousOwner::Admin, now());
    let nowhere = store.hand_over_ownership(nowhere).await;
    assert_eq!(nowhere, Err(StorageError::NotFound));
}

pub(super) async fn either_of_the_two_closes_an_offer<S: Store>(store: S) {
    let s = staffed(&store, 0).await;
    let before = team(&store, s.tenant).await;
    for closes in [s.owner, s.professional] {
        let request = offers(&s, s.professional, now());
        let id = request.offer.id;
        store.offer_ownership(request).await.expect("offer");
        let closed = store.close_transfer(s.tenant, closes, id, now()).await;
        assert_eq!(closed, Ok(()));
        assert_eq!(store.transfer_rows(s.tenant).await, (0, 0));
        let again = store.close_transfer(s.tenant, closes, id, now()).await;
        assert_eq!(again, refused(OwnershipError::UnknownTransfer));
        let late = accepts(s.tenant, s.professional, id, now());
        let late = store.accept_ownership(late).await;
        assert_eq!(late, refused(OwnershipError::UnknownTransfer));
    }
    assert_eq!(team(&store, s.tenant).await, before);
}

/// It is stored until another one takes its place.
pub(super) async fn an_offer_that_is_over_makes_room_for_another<S: Store>(store: S) {
    let s = staffed(&store, 0).await;
    let first = offers(&s, s.admin, now());
    store.offer_ownership(first.clone()).await.expect("first");
    let early = now() + WEEK - SignedDuration::from_secs(1);
    let refusal = store.offer_ownership(offers(&s, s.admin, early)).await;
    assert_eq!(refusal, refused(OwnershipError::AlreadyOffered));
    let second = offers(&s, s.professional, now() + WEEK);
    store
        .offer_ownership(second.clone())
        .await
        .expect("expired");

    // Removed by a statement that knows nothing about offers, as that of the
    // previous version of the server.
    let remove = TeamChange::Remove(s.professional);
    let removed = change_team(&store, s.tenant, s.owner, remove).await;
    removed.expect("remove");
    let at = now() + WEEK;
    assert_eq!(seen(&store, s.tenant, s.owner, at).await, None);
    let closed = store.close_transfer(s.tenant, s.owner, second.offer.id, at);
    assert_eq!(closed.await, refused(OwnershipError::UnknownTransfer));
    let gone = store.accept_ownership(accepts(s.tenant, s.professional, second.offer.id, at));
    assert_eq!(gone.await, refused(OwnershipError::NotAMember));
    // The same email is another member.
    let back = member(s.tenant, PROFESSIONAL, Role::Professional);
    let again = back.member;
    store.add_member(back).await.expect("back");
    assert_eq!(seen(&store, s.tenant, again, at).await, None);
    let third = offers(&s, again, at);
    store.offer_ownership(third.clone()).await.expect("third");
    assert_eq!(
        seen(&store, s.tenant, again, at).await,
        Some(third.offer.id)
    );
    assert_eq!(store.transfer_rows(s.tenant).await, (1, 0));
}

/// Another role is no reason to take the word back.
pub(super) async fn the_recipient_may_change_role_meanwhile<S: Store>(store: S) {
    let s = staffed(&store, 0).await;
    let request = offers(&s, s.admin, now());
    let id = request.offer.id;
    store.offer_ownership(request).await.expect("offer");
    let demote = replaces(s.admin, Role::Professional, None);
    let demoted = change_team(&store, s.tenant, s.owner, demote).await;
    demoted.expect("demote");
    let accepted = store.accept_ownership(accepts(s.tenant, s.admin, id, now()));
    accepted.await.expect("accept");
    let after = team(&store, s.tenant).await;
    assert_eq!(roles(&after)[0], (ADMIN, Role::Owner, None));
}

pub(super) async fn the_operator_hands_over_at_once<S: Store>(store: S) {
    for (address, previous) in [
        (ADMIN, PreviousOwner::Admin),
        (ADMIN, PreviousOwner::Leaves),
        (NEW, PreviousOwner::Admin),
        (NEW, PreviousOwner::Leaves),
    ] {
        let s = staffed(&store, 0).await;
        // Whatever is on offer, even to the same member.
        let open = offers(&s, s.admin, now());
        store.offer_ownership(open.clone()).await.expect("offer");
        let before = team(&store, s.tenant).await.version();
        let request = hands_over(s.tenant, address, previous, now());
        let done = store.hand_over_ownership(request.clone()).await;
        assert_eq!(done, Ok(()));
        let after = team(&store, s.tenant).await;
        assert_eq!(after.version(), before + 1);
        let mut expected = vec![(address, Role::Owner, None)];
        if address == NEW {
            expected.push((ADMIN, Role::Admin, None));
        }
        if previous == PreviousOwner::Admin {
            expected.push((OWNER, Role::Admin, None));
        }
        expected.push((PROFESSIONAL, Role::Professional, None));
        assert_eq!(roles(&after), expected);
        assert_eq!(store.transfer_rows(s.tenant).await, (0, 1));
        let late = store.accept_ownership(accepts(s.tenant, s.admin, open.offer.id, now()));
        assert_eq!(late.await, refused(OwnershipError::UnknownTransfer));

        let again = hands_over(s.tenant, address, previous, now());
        let again = store.hand_over_ownership(again).await;
        assert_eq!(again, refused(OwnershipError::AlreadyOwner));
        assert_eq!(team(&store, s.tenant).await, after);
    }
    let vacant = business(&store, 0).await.fixture.tenant;
    let nobody = hands_over(vacant, NEW, PreviousOwner::Admin, now());
    let nobody = store.hand_over_ownership(nobody).await;
    assert_eq!(nobody, refused(OwnershipError::NoOwner));
}

pub(super) async fn a_full_business_changes_owner_when_the_previous_one_leaves<S: Store>(store: S) {
    let s = staffed(&store, 0).await;
    for n in 3..Collection::Members.max() {
        let one = member(s.tenant, &format!("m{n}@salon.example"), Role::Professional);
        store.add_member(one).await.expect("member");
    }
    let stays = hands_over(s.tenant, NEW, PreviousOwner::Admin, now());
    let full = LimitError::Full(Collection::Members);
    let stays = store.hand_over_ownership(stays).await;
    assert_eq!(stays, Err(StorageError::LimitExceeded(full)));
    let leaves = hands_over(s.tenant, NEW, PreviousOwner::Leaves, now());
    let leaves = store.hand_over_ownership(leaves).await;
    assert_eq!(leaves, Ok(()));
    let after = team(&store, s.tenant).await;
    assert_eq!(after.members().len(), Collection::Members.max());
}

/// The identifier of somebody new has to be new, or nothing is written.
pub(super) async fn a_handover_that_fails_halfway_changes_nothing<S: Store>(store: S) {
    let s = staffed(&store, 0).await;
    store
        .offer_ownership(offers(&s, s.admin, now()))
        .await
        .expect("offer");
    let before = team(&store, s.tenant).await;
    let mut request = hands_over(s.tenant, NEW, PreviousOwner::Leaves, now());
    request.member = s.professional;
    let failed = store.hand_over_ownership(request).await;
    assert!(matches!(failed, Err(StorageError::InvalidRequest(_))));
    // Nor when a job cannot be stored: the same one twice.
    let mut request = hands_over(s.tenant, ADMIN, PreviousOwner::Admin, now());
    let twin = request.jobs[0].clone();
    request.jobs.push(twin);
    let failed = store.hand_over_ownership(request).await;
    assert!(failed.is_err());
    assert_eq!(team(&store, s.tenant).await, before);
    assert_eq!(store.transfer_rows(s.tenant).await, (1, 0));
    assert_eq!(store.stored_jobs(s.tenant).await.len(), 2);
}

/// The two ways to get an owner, for a business that has none.
pub(super) async fn the_first_owner_is_added_and_not_handed_over<S: Store>(store: S) {
    let tenant = business(&store, 0).await.fixture.tenant;
    let admin = member(tenant, ADMIN, Role::Admin);
    store.add_member(admin.clone()).await.expect("admin");
    let over = hands_over(tenant, ADMIN, PreviousOwner::Admin, now());
    let over = store.hand_over_ownership(over).await;
    assert_eq!(over, refused(OwnershipError::NoOwner));
    let first = NewMember {
        ..member(tenant, OWNER, Role::Owner)
    };
    store.add_member(first).await.expect("owner");
    let over = hands_over(tenant, ADMIN, PreviousOwner::Leaves, now() + hours(1));
    assert_eq!(store.hand_over_ownership(over).await, Ok(()));
    assert_eq!(owners(&team(&store, tenant).await), [admin.member]);
}
