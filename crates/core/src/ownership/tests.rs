use uuid::Uuid;

use super::*;
use crate::ids::StaffId;

const OWNER: u128 = 1;
const ADMIN: u128 = 2;
const PROFESSIONAL: u128 = 3;
const NOBODY: u128 = 9;

const OFFER: u128 = 50;

fn job_id(n: u128) -> JobId {
    JobId::new(Uuid::from_u128(n))
}

fn at(second: i64) -> Timestamp {
    Timestamp::from_second(1_900_000_000 + second).expect("instant")
}

const DAY: i64 = 24 * 3600;

fn user(n: u128) -> UserId {
    UserId::new(Uuid::from_u128(n))
}

fn transfer(n: u128) -> TransferId {
    TransferId::new(Uuid::from_u128(n))
}

fn email(n: u128) -> MemberEmail {
    MemberEmail::new(&format!("m{n}@salon.example")).expect("email")
}

/// Everybody is a professional of the same number.
fn member(n: u128, role: Role) -> TeamMember {
    TeamMember {
        id: user(n),
        email: email(n),
        role,
        staff: Some(StaffId::new(Uuid::from_u128(n))),
    }
}

fn team() -> Team {
    Team::new(
        7,
        vec![
            member(OWNER, Role::Owner),
            member(ADMIN, Role::Admin),
            member(PROFESSIONAL, Role::Professional),
        ],
    )
}

fn offer_to(recipient: u128) -> OwnershipOffer {
    let to = user(recipient);
    OwnershipOffer::new(
        transfer(OFFER),
        user(OWNER),
        to,
        PreviousOwner::Admin,
        at(0),
    )
}

#[test]
fn an_offer_lasts_seven_days_from_a_whole_second() {
    let late = at(0) + SignedDuration::from_millis(999);
    let to = user(ADMIN);
    let made = OwnershipOffer::new(transfer(1), user(OWNER), to, PreviousOwner::Leaves, late);
    assert_eq!(
        (made.id, made.owner, made.recipient),
        (transfer(1), user(OWNER), to)
    );
    assert_eq!(made.previous_owner, PreviousOwner::Leaves);
    assert_eq!((made.requested, made.expires), (at(0), at(7 * DAY)));
}

#[test]
fn what_the_previous_owner_does_reads_back() {
    for (kind, name) in [
        (PreviousOwner::Admin, "admin"),
        (PreviousOwner::Leaves, "leaves"),
    ] {
        assert_eq!(kind.as_str(), name);
        assert_eq!(PreviousOwner::parse(name), Some(kind));
    }
    assert_eq!(PreviousOwner::parse("owner"), None);
}

#[test]
fn an_offer_is_open_while_both_can_keep_their_word() {
    let is_open = |team: &Team, offer: OwnershipOffer, now| {
        Ownership::new(team, Some(offer), now).open().is_some()
    };
    let offer = offer_to(ADMIN);
    assert!(is_open(&team(), offer, at(0)));
    assert!(is_open(&team(), offer, at(7 * DAY - 1)));
    assert!(!is_open(&team(), offer, at(7 * DAY)), "expired");
    assert!(
        !is_open(&team(), offer_to(NOBODY), at(0)),
        "the recipient left"
    );
    let handed_over = Team::new(
        8,
        vec![member(OWNER, Role::Admin), member(ADMIN, Role::Owner)],
    );
    assert!(
        !is_open(&handed_over, offer, at(0)),
        "the owner is another one"
    );
    let without = Team::new(8, vec![member(ADMIN, Role::Admin)]);
    assert!(!is_open(&without, offer, at(0)), "the owner is gone");
    assert_eq!(Ownership::new(&team(), None, at(0)).open(), None);
}

#[test]
fn only_the_two_it_is_about_see_an_offer() {
    let team = team();
    let offer = offer_to(PROFESSIONAL);
    let ownership = Ownership::new(&team, Some(offer), at(0));
    let expected = OpenTransfer {
        offer,
        recipient: email(PROFESSIONAL),
    };
    assert_eq!(ownership.open(), Some(expected.clone()));
    for (who, seen) in [
        (OWNER, Some(expected.clone())),
        (PROFESSIONAL, Some(expected)),
        (ADMIN, None),
        (NOBODY, None),
    ] {
        assert_eq!(ownership.seen_by(user(who)), seen, "{who}");
    }
    let expired = Ownership::new(&team, Some(offer), at(7 * DAY));
    assert_eq!(expired.seen_by(user(OWNER)), None);
}

#[test]
fn who_may_offer_to_whom() {
    use OwnershipError::{AlreadyOwner, Forbidden, NotAMember, SignInNotRecent, UnknownMember};
    let team = team();
    let ownership = Ownership::new(&team, None, at(600));
    for (actor, signed_in, recipient, expected) in [
        (OWNER, 0, ADMIN, Ok(())),
        (OWNER, 0, PROFESSIONAL, Ok(())),
        (OWNER, 0, OWNER, Err(AlreadyOwner)),
        (OWNER, 0, NOBODY, Err(UnknownMember)),
        // A session that is not recent learns nothing about the members.
        (OWNER, -1, NOBODY, Err(SignInNotRecent)),
        (OWNER, -1, ADMIN, Err(SignInNotRecent)),
        (ADMIN, -1, PROFESSIONAL, Err(Forbidden)),
        (ADMIN, 0, ADMIN, Err(Forbidden)),
        (PROFESSIONAL, 0, ADMIN, Err(Forbidden)),
        (NOBODY, 0, ADMIN, Err(NotAMember)),
    ] {
        let found = ownership.check_offer(user(actor), at(signed_in), user(recipient));
        assert_eq!(found, expected, "{actor} at {signed_in} to {recipient}");
    }
}

#[test]
fn there_is_one_open_offer_at_most() {
    let team = team();
    let offers = |stored, now| {
        let ownership = Ownership::new(&team, Some(stored), now);
        ownership.check_offer(user(OWNER), now, user(ADMIN))
    };
    let open = Err(OwnershipError::AlreadyOffered);
    assert_eq!(offers(offer_to(ADMIN), at(7 * DAY - 1)), open);
    assert_eq!(offers(offer_to(PROFESSIONAL), at(0)), open);
    assert_eq!(offers(offer_to(ADMIN), at(7 * DAY)), Ok(()), "expired");
    assert_eq!(offers(offer_to(NOBODY), at(0)), Ok(()), "to who left");
}

#[test]
fn who_may_close_an_offer() {
    use OwnershipError::{NotAMember, UnknownTransfer};
    let team = team();
    let ownership = Ownership::new(&team, Some(offer_to(PROFESSIONAL)), at(0));
    for (actor, id, expected) in [
        (OWNER, OFFER, Ok(())),
        (PROFESSIONAL, OFFER, Ok(())),
        (ADMIN, OFFER, Err(UnknownTransfer)),
        (NOBODY, OFFER, Err(NotAMember)),
        (OWNER, OFFER + 1, Err(UnknownTransfer)),
        (PROFESSIONAL, OFFER + 1, Err(UnknownTransfer)),
    ] {
        let found = ownership.check_close(user(actor), transfer(id));
        assert_eq!(found, expected, "{actor} closes {id}");
    }
    let expired = Ownership::new(&team, Some(offer_to(PROFESSIONAL)), at(7 * DAY));
    let closed = expired.check_close(user(OWNER), transfer(OFFER));
    assert_eq!(closed, Err(UnknownTransfer));
}

#[test]
fn who_may_accept_an_offer() {
    use OwnershipError::{Forbidden, NotAMember, SignInNotRecent, UnknownTransfer};
    let team = team();
    let now = at(600);
    let ownership = Ownership::new(&team, Some(offer_to(PROFESSIONAL)), now);
    for (actor, signed_in, id, expected) in [
        (PROFESSIONAL, 0, OFFER, None),
        (PROFESSIONAL, -1, OFFER, Some(SignInNotRecent)),
        (PROFESSIONAL, 0, OFFER + 1, Some(UnknownTransfer)),
        (OWNER, 0, OFFER, Some(Forbidden)),
        (OWNER, 0, OFFER + 1, Some(UnknownTransfer)),
        // It says nothing about the offer, whatever the session is.
        (ADMIN, 0, OFFER, Some(UnknownTransfer)),
        (ADMIN, -1, OFFER, Some(UnknownTransfer)),
        (NOBODY, 0, OFFER, Some(NotAMember)),
    ] {
        let found = ownership.accept(user(actor), at(signed_in), transfer(id));
        assert_eq!(found.err(), expected, "{actor} at {signed_in} accepts {id}");
    }
    let expired = Ownership::new(&team, Some(offer_to(PROFESSIONAL)), at(7 * DAY));
    let late = expired.accept(user(PROFESSIONAL), at(7 * DAY), transfer(OFFER));
    assert_eq!(late, Err(UnknownTransfer));
}

#[test]
fn accepting_changes_two_roles_and_no_professional() {
    let team = team();
    for (previous_owner, stays) in [
        (PreviousOwner::Admin, Some(member(OWNER, Role::Admin))),
        (PreviousOwner::Leaves, None),
    ] {
        let offer = OwnershipOffer {
            previous_owner,
            ..offer_to(PROFESSIONAL)
        };
        let ownership = Ownership::new(&team, Some(offer), at(0));
        let handover = ownership.accept(user(PROFESSIONAL), at(0), transfer(OFFER));
        let handover = handover.expect("accepted");
        let expected = Handover {
            previous: member(OWNER, Role::Owner),
            previous_owner,
            next: member(PROFESSIONAL, Role::Owner),
            joins: false,
        };
        assert_eq!(handover, expected);
        assert_eq!(handover.previous_stays_as(), stays);
        let parties = TransferParties {
            owner: email(OWNER),
            recipient: email(PROFESSIONAL),
            previous_owner,
        };
        assert_eq!(handover.parties(), parties);
    }
}

#[test]
fn the_operator_hands_over_to_a_member_or_to_somebody_new() {
    let team = team();
    let ownership = Ownership::new(&team, None, at(0));
    let fresh = user(20);
    let known = ownership.hand_over(fresh, &email(ADMIN), PreviousOwner::Leaves);
    let expected = Handover {
        previous: member(OWNER, Role::Owner),
        previous_owner: PreviousOwner::Leaves,
        next: member(ADMIN, Role::Owner),
        joins: false,
    };
    assert_eq!(known, Ok(expected));
    let new = ownership.hand_over(fresh, &email(20), PreviousOwner::Admin);
    let expected = Handover {
        previous: member(OWNER, Role::Owner),
        previous_owner: PreviousOwner::Admin,
        next: TeamMember {
            staff: None,
            ..member(20, Role::Owner)
        },
        joins: true,
    };
    assert_eq!(new, Ok(expected));
}

#[test]
fn the_operator_cannot_hand_over_what_makes_no_sense() {
    let team = team();
    let again =
        Ownership::new(&team, None, at(0)).hand_over(user(20), &email(OWNER), PreviousOwner::Admin);
    assert_eq!(again, Err(OwnershipError::AlreadyOwner));
    let nobody = Team::new(1, vec![member(ADMIN, Role::Admin)]);
    let nobody = Ownership::new(&nobody, None, at(0)).hand_over(
        user(20),
        &email(ADMIN),
        PreviousOwner::Admin,
    );
    assert_eq!(nobody, Err(OwnershipError::NoOwner));
}

/// Who leaves makes room for who comes.
#[test]
fn a_full_business_takes_a_new_owner_only_when_the_previous_one_leaves() {
    let full = Collection::Members.max();
    let others = (100..).take(full - 1);
    let mut members: Vec<_> = others.map(|n| member(n, Role::Professional)).collect();
    members.push(member(OWNER, Role::Owner));
    let team = Team::new(1, members);
    let ownership = Ownership::new(&team, None, at(0));
    let takes = |n, previous| ownership.hand_over(user(20), &email(n), previous).err();
    let limit = Collection::Members.check_another(full).expect_err("full");
    assert_eq!(
        takes(20, PreviousOwner::Admin),
        Some(OwnershipError::Limit(limit))
    );
    assert_eq!(takes(20, PreviousOwner::Leaves), None);
    assert_eq!(takes(100, PreviousOwner::Admin), None, "nobody comes");
}

#[test]
fn each_email_goes_to_one_of_the_two() {
    use OwnershipEmail::{Invitation, NewOwner, OfferNotice, PreviousOwner as Previous};
    let parties = TransferParties {
        owner: email(OWNER),
        recipient: email(ADMIN),
        previous_owner: PreviousOwner::Leaves,
    };
    let expected = [
        (Invitation, "panel.ownership_invitation", ADMIN, true),
        (OfferNotice, "panel.ownership_offer_notice", OWNER, true),
        (NewOwner, "panel.ownership_new_owner", ADMIN, false),
        (Previous, "panel.ownership_previous_owner", OWNER, false),
    ];
    assert_eq!(OwnershipEmail::ALL, expected.map(|(kind, ..)| kind));
    for (kind, name, to, about_offer) in expected {
        assert_eq!(kind.job_kind().as_str(), name);
        assert_eq!(parties.addressee(kind), &email(to), "{name}");
        assert_eq!(kind.is_about_an_offer(), about_offer, "{name}");
    }
}

#[test]
fn the_parties_of_an_offer_are_known_while_it_is_open() {
    let team = team();
    let ownership = Ownership::new(&team, Some(offer_to(ADMIN)), at(0));
    let parties = TransferParties {
        owner: email(OWNER),
        recipient: email(ADMIN),
        previous_owner: PreviousOwner::Admin,
    };
    assert_eq!(ownership.parties(transfer(OFFER)), Some(parties));
    assert_eq!(ownership.parties(transfer(OFFER + 1)), None, "replaced");
    let expired = Ownership::new(&team, Some(offer_to(ADMIN)), at(7 * DAY));
    assert_eq!(expired.parties(transfer(OFFER)), None);
}

#[test]
fn the_jobs_only_name_the_transfer() {
    let job = |n| JobId::new(Uuid::from_u128(n));
    let payload = format!("{{\"transfer_id\":\"{}\"}}", Uuid::from_u128(OFFER));
    let shape = |jobs: Vec<NewJob>| -> Vec<_> {
        let shape = |found: NewJob| {
            assert_eq!(found.payload.as_json(), payload);
            assert_eq!(found.max_attempts.get(), 12);
            (found.id, found.kind.as_str().to_owned(), found.run_at)
        };
        jobs.into_iter().map(shape).collect()
    };
    let offered = offer_jobs([job(1), job(2)], transfer(OFFER), at(0)).expect("jobs");
    let expected = [
        (job(1), "panel.ownership_invitation".to_owned(), at(0)),
        (job(2), "panel.ownership_offer_notice".to_owned(), at(0)),
    ];
    assert_eq!(shape(offered), expected);
    let done = handover_jobs([job(1), job(2), job(3)], transfer(OFFER), at(0)).expect("jobs");
    let expected = [
        (job(1), "panel.ownership_new_owner".to_owned(), at(0)),
        (job(2), "panel.ownership_previous_owner".to_owned(), at(0)),
        (job(3), "panel.ownership_forget".to_owned(), at(7 * DAY)),
    ];
    assert_eq!(shape(done), expected);
}

#[test]
fn a_transfer_is_forgotten_once_its_notices_are_finished_or_after_a_month() {
    let month = 30 * DAY;
    // Whatever its age.
    for now in [0, 7 * DAY, month, 2 * month] {
        assert_eq!(forget_later(at(0), false, at(now)), None);
    }
    let waits = |now| forget_later(at(0), true, at(now));
    assert_eq!(waits(7 * DAY), Some(at(8 * DAY)));
    assert_eq!(waits(29 * DAY), Some(at(month)));
    assert_eq!(waits(month - 1), Some(at(month)));
    assert_eq!(waits(month), None);
    assert_eq!(waits(month + 1), None);
}

#[test]
fn forgetting_later_is_the_same_job_again() {
    let again = forget_job(job_id(3), transfer(OFFER), at(7 * DAY)).expect("job");
    let done =
        handover_jobs([job_id(1), job_id(2), job_id(3)], transfer(OFFER), at(0)).expect("jobs");
    assert_eq!(again, done[2]);
}
