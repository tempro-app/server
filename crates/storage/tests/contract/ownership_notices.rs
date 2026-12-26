//! What the emails about a transfer say, and how long their addresses are kept.

use std::num::NonZeroUsize;

use jiff::{SignedDuration, Timestamp};
use tempro_core::{
    ClaimRequest, ClaimedJob, JobErrorCode, OwnershipEmail, PreviousOwner, Settlement, TransferId,
    TransferParties,
};
use uuid::Uuid;

use super::ownership::{NEW, WEEK};
use super::support::ownership::{accepts, forgets, hands_over, notice, offers, offers_and_leaves};
use super::support::panel::{OWNER, email};
use super::support::team::{ADMIN, PROFESSIONAL, staffed};
use super::support::{Store, mins, now};

pub(super) async fn an_email_about_an_offer_needs_the_offer<S: Store>(store: S) {
    let s = staffed(&store, 0).await;
    let request = offers_and_leaves(&s, s.professional, now());
    let id = request.offer.id;
    store.offer_ownership(request).await.expect("offer");
    let says = async |id, email, at| {
        let found = store.ownership_notice(notice(s.tenant, id, email, at));
        found.await.expect("notice").map(|notice| notice.parties)
    };
    let parties = TransferParties {
        owner: email(OWNER),
        recipient: email(PROFESSIONAL),
        previous_owner: PreviousOwner::Leaves,
    };
    let of_an_offer = [OwnershipEmail::Invitation, OwnershipEmail::OfferNotice];
    for kind in of_an_offer {
        assert_eq!(says(id, kind, now()).await, Some(parties.clone()));
        assert_eq!(says(id, kind, now() + WEEK).await, None, "expired");
        let unknown = TransferId::new(Uuid::new_v4());
        assert_eq!(says(unknown, kind, now()).await, None);
    }
    for kind in [OwnershipEmail::NewOwner, OwnershipEmail::PreviousOwner] {
        assert_eq!(says(id, kind, now()).await, None, "not done");
    }
    let whole = notice(s.tenant, id, OwnershipEmail::Invitation, now());
    let whole = store.ownership_notice(whole).await.expect("notice");
    let whole = whole.expect("open");
    let settings = &s.business.settings;
    assert_eq!(whole.business, settings.name);
    assert_eq!(whole.locale, settings.locale);

    // Closed, and another one in its place.
    let closed = store.close_transfer(s.tenant, s.owner, id, now()).await;
    closed.expect("close");
    let next = offers(&s, s.professional, now());
    store.offer_ownership(next).await.expect("next");
    for kind in of_an_offer {
        assert_eq!(says(id, kind, now()).await, None, "closed");
    }
}

/// Also the one of who is no longer a member.
pub(super) async fn the_notices_of_a_transfer_reach_both_until_it_is_forgotten<S: Store>(store: S) {
    let s = staffed(&store, 0).await;
    let request = offers_and_leaves(&s, s.admin, now());
    let id = request.offer.id;
    store.offer_ownership(request).await.expect("offer");
    // It is not done: there is nothing to forget.
    let early = store.forget_transfer(forgets(s.tenant, id, now())).await;
    assert_eq!(early, Ok(None));
    assert_eq!(store.transfer_rows(s.tenant).await, (1, 0));
    let accept = accepts(s.tenant, s.admin, id, now());
    store.accept_ownership(accept).await.expect("accept");
    // Another transfer does not touch it, whatever it does to the members.
    let next = hands_over(s.tenant, NEW, PreviousOwner::Leaves, now());
    store.hand_over_ownership(next).await.expect("next");
    let says = async |kind| {
        let found = store.ownership_notice(notice(s.tenant, id, kind, now() + WEEK));
        found.await.expect("notice").map(|notice| notice.parties)
    };
    let parties = TransferParties {
        owner: email(OWNER),
        recipient: email(ADMIN),
        previous_owner: PreviousOwner::Leaves,
    };
    for kind in [OwnershipEmail::NewOwner, OwnershipEmail::PreviousOwner] {
        assert_eq!(says(kind).await, Some(parties.clone()));
    }
    for kind in [OwnershipEmail::Invitation, OwnershipEmail::OfferNotice] {
        assert_eq!(says(kind).await, None, "accepted");
    }
    assert_eq!(store.transfer_rows(s.tenant).await, (0, 2));
    // Those of the other transfer are not finished, which does not matter.
    settle_notices(&store, id).await;
    for _ in 0..2 {
        let forgotten = store
            .forget_transfer(forgets(s.tenant, id, now() + WEEK))
            .await;
        assert_eq!(forgotten, Ok(None));
        assert_eq!(says(OwnershipEmail::PreviousOwner).await, None);
        assert_eq!(store.transfer_rows(s.tenant).await, (0, 1));
    }
}

/// Claims the notices that are due at `at`, those of every tenant included.
async fn claim_notices<S: Store>(store: &S, at: Timestamp) -> Vec<ClaimedJob> {
    let request = ClaimRequest {
        kinds: vec![
            OwnershipEmail::NewOwner.job_kind(),
            OwnershipEmail::PreviousOwner.job_kind(),
        ],
        limit: NonZeroUsize::new(100).expect("positive"),
        now: at,
        leased_until: at + mins(1),
    };
    store.claim(request).await.expect("claim").jobs
}

/// Sends the notices of `transfer`; the others stay held.
async fn settle_notices<S: Store>(store: &S, transfer: TransferId) {
    let id = transfer.as_uuid().to_string();
    let claimed = claim_notices(store, now()).await;
    let own = claimed.iter().filter(|j| j.payload.as_json().contains(&id));
    let mut settled = 0;
    for job in own {
        let done = store.complete(job.claim()).await;
        assert_eq!(done, Ok(Settlement::Applied));
        settled += 1;
    }
    assert_eq!(settled, 2);
}

/// Waiting, held or to be tried again: whoever left still has to be told.
pub(super) async fn the_addresses_stay_while_a_notice_is_unfinished<S: Store>(store: S) {
    let s = staffed(&store, 0).await;
    let request = hands_over(s.tenant, ADMIN, PreviousOwner::Leaves, now());
    let id = request.transfer;
    store.hand_over_ownership(request).await.expect("done");
    let week = now() + WEEK;
    let day = SignedDuration::from_hours(24);
    let mut forgetting = 1;
    let mut waits = async |at: Timestamp| {
        let request = forgets(s.tenant, id, at);
        let next = request.next;
        let later = store.forget_transfer(request).await;
        assert_eq!(later, Ok(Some(at + day)));
        assert_eq!(store.transfer_rows(s.tenant).await, (0, 1));
        // Another job, with all its attempts.
        forgetting += 1;
        let jobs = store.stored_jobs(s.tenant).await;
        let jobs: Vec<_> = jobs
            .iter()
            .filter(|j| j.kind == "panel.ownership_forget")
            .collect();
        assert_eq!(jobs.len(), forgetting);
        let added = jobs.iter().find(|job| job.id == next).expect("added");
        assert_eq!((added.run_at, added.attempts), ((at + day).as_second(), 0));
        assert_eq!(added.payload, jobs[0].payload);
    };
    waits(week).await;
    let claimed = claim_notices(&store, week).await;
    let [one, two] = &claimed[..] else {
        panic!("two notices");
    };
    waits(week).await;
    let done = store.complete(one.claim()).await;
    assert_eq!(done, Ok(Settlement::Applied));
    let code = JobErrorCode::new("test_code");
    let retried = store.retry(two.claim(), week + mins(1), code).await;
    assert_eq!(retried, Ok(Settlement::Applied));
    waits(week).await;
    // Given up is finished too, though its row stays.
    let claimed = claim_notices(&store, week + mins(1)).await;
    let given_up = store.fail(claimed[0].claim(), week, code).await;
    assert_eq!(given_up, Ok(Settlement::Applied));
    let forgotten = store.forget_transfer(forgets(s.tenant, id, week)).await;
    assert_eq!(forgotten, Ok(None));
    assert_eq!(store.transfer_rows(s.tenant).await, (0, 0));
}

/// Such as on a server that has no mail server any more.
pub(super) async fn after_a_month_the_addresses_go_whatever_waits<S: Store>(store: S) {
    let s = staffed(&store, 0).await;
    let request = hands_over(s.tenant, ADMIN, PreviousOwner::Leaves, now());
    let id = request.transfer;
    store.hand_over_ownership(request).await.expect("done");
    let month = now() + SignedDuration::from_hours(30 * 24);
    let second = SignedDuration::from_secs(1);
    let early = store
        .forget_transfer(forgets(s.tenant, id, month - second))
        .await;
    assert_eq!(early, Ok(Some(month)));
    assert_eq!(store.transfer_rows(s.tenant).await, (0, 1));
    let before = store.stored_jobs(s.tenant).await.len();
    let forgotten = store.forget_transfer(forgets(s.tenant, id, month)).await;
    assert_eq!(forgotten, Ok(None));
    assert_eq!(store.transfer_rows(s.tenant).await, (0, 0));
    assert_eq!(store.stored_jobs(s.tenant).await.len(), before);
    // A notice that runs after all has nobody to write to.
    let late = notice(s.tenant, id, OwnershipEmail::PreviousOwner, month);
    assert_eq!(store.ownership_notice(late).await, Ok(None));
}

/// Without a mail server there is nobody to keep the addresses for.
pub(super) async fn without_emails_no_address_is_kept<S: Store>(store: S) {
    let s = staffed(&store, 0).await;
    let mut request = offers(&s, s.admin, now());
    request.jobs.clear();
    let id = request.offer.id;
    store.offer_ownership(request).await.expect("offer");
    let mut accept = accepts(s.tenant, s.admin, id, now());
    accept.jobs.clear();
    store.accept_ownership(accept).await.expect("accept");
    let mut request = hands_over(s.tenant, NEW, PreviousOwner::Admin, now());
    request.jobs.clear();
    store.hand_over_ownership(request).await.expect("hand over");
    assert_eq!(store.transfer_rows(s.tenant).await, (0, 0));
    assert!(store.stored_jobs(s.tenant).await.is_empty());
}
