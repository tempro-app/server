//! Decisions about one transfer that are made at the same moment.

use tempro_core::{
    OwnershipError, PreviousOwner, Role, StorageError, Team, TeamChange, TransferId, UserId,
};

use super::ownership::{NEW, refused, seen};
use super::support::ownership::{accepts, hands_over, offers};
use super::support::team::{Staffed, staffed, team};
use super::support::{Store, now};

pub(super) fn owners(team: &Team) -> Vec<UserId> {
    let members = team.members().iter();
    let owners = members.filter(|m| m.role == Role::Owner);
    owners.map(|m| m.id).collect()
}

async fn offered<S: Store>(store: &S) -> (Staffed, TransferId) {
    let s = staffed(store, 0).await;
    let request = offers(&s, s.professional, now());
    let id = request.offer.id;
    store.offer_ownership(request).await.expect("offer");
    (s, id)
}

pub(super) async fn simultaneous_offers_make_one<S: Store>(store: S) {
    for _ in 0..5 {
        let s = staffed(&store, 0).await;
        let tasks: Vec<_> = (0..8)
            .map(|n| {
                let recipient = [s.admin, s.professional][n % 2];
                let (store, request) = (store.clone(), offers(&s, recipient, now()));
                tokio::spawn(async move { store.offer_ownership(request).await })
            })
            .collect();
        let mut made = Vec::new();
        for task in tasks {
            match task.await.expect("task") {
                Ok(open) => made.push(open.offer.id),
                error => assert_eq!(error, refused(OwnershipError::AlreadyOffered)),
            }
        }
        assert_eq!(made.len(), 1);
        let open = seen(&store, s.tenant, s.owner, now()).await;
        assert_eq!(open, Some(made[0]));
        // Those that lost sent nothing.
        assert_eq!(store.stored_jobs(s.tenant).await.len(), 2);
    }
}

pub(super) async fn an_offer_is_accepted_once<S: Store>(store: S) {
    let (s, id) = offered(&store).await;
    let before = team(&store, s.tenant).await.version();
    let tasks: Vec<_> = (0..8)
        .map(|_| {
            let accept = accepts(s.tenant, s.professional, id, now());
            let store = store.clone();
            tokio::spawn(async move { store.accept_ownership(accept).await })
        })
        .collect();
    let mut won = 0;
    for task in tasks {
        match task.await.expect("task") {
            Ok(_) => won += 1,
            error => assert_eq!(error, refused(OwnershipError::UnknownTransfer)),
        }
    }
    assert_eq!(won, 1);
    let after = team(&store, s.tenant).await;
    assert_eq!(
        (after.version(), owners(&after)),
        (before + 1, vec![s.professional])
    );
    assert_eq!(store.transfer_rows(s.tenant).await, (0, 1));
}

/// Whoever comes second finds what the first one did.
pub(super) async fn accepting_and_closing_at_once_do_one_of_them<S: Store>(store: S) {
    for round in 0..10 {
        let (s, id) = offered(&store).await;
        let party = [s.owner, s.professional][round % 2];
        let accept = accepts(s.tenant, s.professional, id, now());
        let (one, two) = (store.clone(), store.clone());
        let accepting = tokio::spawn(async move { one.accept_ownership(accept).await });
        let closing =
            tokio::spawn(async move { two.close_transfer(s.tenant, party, id, now()).await });
        let accepted = accepting.await.expect("task").map(drop);
        let closed = closing.await.expect("task");
        let lost = refused(OwnershipError::UnknownTransfer);
        let owner = if accepted.is_ok() {
            assert_eq!(closed, lost);
            s.professional
        } else {
            assert_eq!((accepted, closed), (lost, Ok(())));
            s.owner
        };
        assert_eq!(owners(&team(&store, s.tenant).await), [owner]);
        assert_eq!(seen(&store, s.tenant, s.owner, now()).await, None);
    }
}

/// The owner changes their mind in another tab.
pub(super) async fn accepting_and_removing_the_recipient_at_once_do_one_of_them<S: Store>(
    store: S,
) {
    for _ in 0..10 {
        let (s, id) = offered(&store).await;
        let version = team(&store, s.tenant).await.version();
        let accept = accepts(s.tenant, s.professional, id, now());
        let remove = TeamChange::Remove(s.professional);
        let (one, two) = (store.clone(), store.clone());
        let accepting = tokio::spawn(async move { one.accept_ownership(accept).await });
        let removing =
            tokio::spawn(async move { two.change_team(s.tenant, s.owner, version, remove).await });
        let accepted = accepting.await.expect("task");
        let removed = removing.await.expect("task");
        let after = team(&store, s.tenant).await;
        if accepted.is_ok() {
            // An admin now, who does not remove the owner.
            assert_eq!(removed, Err(StorageError::StaleVersion));
            assert_eq!(owners(&after), [s.professional]);
        } else {
            assert_eq!(accepted, refused(OwnershipError::NotAMember));
            removed.expect("removed");
            assert_eq!(owners(&after), [s.owner]);
        }
        assert_eq!(after.version(), version + 1);
    }
}

/// The word of the operator is the last one.
pub(super) async fn the_operator_wins_over_whoever_accepts_at_once<S: Store>(store: S) {
    for _ in 0..10 {
        let (s, id) = offered(&store).await;
        let accept = accepts(s.tenant, s.professional, id, now());
        let operator = hands_over(s.tenant, NEW, PreviousOwner::Admin, now());
        let new = operator.member;
        let (one, two) = (store.clone(), store.clone());
        let accepting = tokio::spawn(async move { one.accept_ownership(accept).await });
        let handing = tokio::spawn(async move { two.hand_over_ownership(operator).await });
        let accepted = accepting.await.expect("task");
        assert_eq!(handing.await.expect("task"), Ok(()));
        if accepted.is_err() {
            assert_eq!(accepted, refused(OwnershipError::UnknownTransfer));
        }
        let after = team(&store, s.tenant).await;
        assert_eq!(owners(&after), [new]);
        assert_eq!(after.members().len(), 4);
    }
}
