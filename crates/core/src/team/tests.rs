use uuid::Uuid;

use super::*;
use crate::configuration::Collection;

const ROLES: [Role; 3] = [Role::Owner, Role::Admin, Role::Professional];

const OWNER: u128 = 1;
const ADMIN: u128 = 2;
const PROFESSIONAL: u128 = 3;
/// Others with the same roles, so that an admin can act on another one.
const SECOND_ADMIN: u128 = 4;
const SECOND_PROFESSIONAL: u128 = 5;
const NOBODY: u128 = 9;

/// The professional the member [`PROFESSIONAL`] is.
const LINKED: u128 = 100;
/// One without a member.
const FREE: u128 = 101;

fn user(n: u128) -> UserId {
    UserId::new(Uuid::from_u128(n))
}

fn staff(n: u128) -> StaffId {
    StaffId::new(Uuid::from_u128(n))
}

fn professionals() -> [StaffId; 2] {
    [staff(LINKED), staff(FREE)]
}

fn member(n: u128, role: Role) -> TeamMember {
    TeamMember {
        id: user(n),
        email: MemberEmail::new(&format!("m{n}@salon.example")).expect("email"),
        role,
        staff: None,
    }
}

fn team() -> Team {
    let linked = TeamMember {
        staff: Some(staff(LINKED)),
        ..member(PROFESSIONAL, Role::Professional)
    };
    Team::new(
        7,
        vec![
            member(SECOND_PROFESSIONAL, Role::Professional),
            linked,
            member(SECOND_ADMIN, Role::Admin),
            member(ADMIN, Role::Admin),
            member(OWNER, Role::Owner),
        ],
    )
}

fn check(actor: u128, change: &TeamChange) -> Result<(), TeamError> {
    team().check(user(actor), 7, change, &professionals())
}

fn replace(n: u128, role: Role, staff: Option<StaffId>) -> TeamChange {
    TeamChange::Replace {
        member: user(n),
        role,
        staff,
    }
}

#[test]
fn members_are_listed_by_role_and_then_by_email() {
    let listed: Vec<_> = team().members().iter().map(|m| m.id).collect();
    let expected = [
        OWNER,
        ADMIN,
        SECOND_ADMIN,
        PROFESSIONAL,
        SECOND_PROFESSIONAL,
    ];
    assert_eq!(listed, expected.map(user));
    assert_eq!(team().version(), 7);
}

/// Every role that acts, on every role there is, for every role to give. The
/// expected answers are written out, not computed.
#[test]
fn who_may_give_which_role_to_whom() {
    use Role::{Admin, Owner, Professional};
    use TeamError::{Forbidden, OwnerStays, RoleNotGiven};
    let ok = Ok(());
    for (actor, target, given) in [
        (OWNER, OWNER, [ok, Err(OwnerStays), Err(OwnerStays)]),
        (OWNER, ADMIN, [Err(RoleNotGiven), ok, ok]),
        (OWNER, PROFESSIONAL, [Err(RoleNotGiven), ok, ok]),
        (ADMIN, OWNER, [Err(Forbidden); 3]),
        // Neither the own row nor that of another admin.
        (ADMIN, ADMIN, [Err(Forbidden); 3]),
        (ADMIN, SECOND_ADMIN, [Err(Forbidden); 3]),
        (ADMIN, PROFESSIONAL, [Err(RoleNotGiven), Err(Forbidden), ok]),
        (PROFESSIONAL, OWNER, [Err(Forbidden); 3]),
        (PROFESSIONAL, ADMIN, [Err(Forbidden); 3]),
        (PROFESSIONAL, PROFESSIONAL, [Err(Forbidden); 3]),
        (PROFESSIONAL, SECOND_PROFESSIONAL, [Err(Forbidden); 3]),
        (NOBODY, OWNER, [Err(TeamError::NotAMember); 3]),
        (NOBODY, PROFESSIONAL, [Err(TeamError::NotAMember); 3]),
    ] {
        for (role, expected) in [Owner, Admin, Professional].into_iter().zip(given) {
            let found = check(actor, &replace(target, role, None));
            assert_eq!(found, expected, "{actor} gives {role:?} to {target}");
        }
    }
}

#[test]
fn who_may_add_whom() {
    use TeamError::{Forbidden, NotAMember, RoleNotGiven};
    let ok = Ok(());
    for (actor, expected) in [
        (OWNER, [Err(RoleNotGiven), ok, ok]),
        (ADMIN, [Err(RoleNotGiven), Err(Forbidden), ok]),
        (PROFESSIONAL, [Err(Forbidden); 3]),
        (NOBODY, [Err(NotAMember); 3]),
    ] {
        for (role, expected) in ROLES.into_iter().zip(expected) {
            let found = check(actor, &TeamChange::Add(member(20, role)));
            assert_eq!(found, expected, "{actor} adds {role:?}");
        }
    }
}

#[test]
fn who_may_remove_whom() {
    use TeamError::{Forbidden, NotAMember, OwnerStays};
    let ok = Ok(());
    let targets = [OWNER, ADMIN, SECOND_ADMIN, PROFESSIONAL];
    for (actor, expected) in [
        (OWNER, [Err(OwnerStays), ok, ok, ok]),
        (ADMIN, [Err(Forbidden), Err(Forbidden), Err(Forbidden), ok]),
        (PROFESSIONAL, [Err(Forbidden); 4]),
        (NOBODY, [Err(NotAMember); 4]),
    ] {
        for (target, expected) in targets.into_iter().zip(expected) {
            let found = check(actor, &TeamChange::Remove(user(target)));
            assert_eq!(found, expected, "{actor} removes {target}");
        }
    }
}

/// Who may not manage the business learns nothing about its version.
#[test]
fn the_authority_comes_before_the_version_and_that_before_the_rest() {
    let team = team();
    let unknown = TeamChange::Remove(user(NOBODY));
    for version in [0, 6, 8, u64::MAX] {
        for (actor, expected) in [
            (OWNER, TeamError::StaleVersion),
            (ADMIN, TeamError::StaleVersion),
            (PROFESSIONAL, TeamError::Forbidden),
            (NOBODY, TeamError::NotAMember),
        ] {
            let found = team.check(user(actor), version, &unknown, &[]);
            assert_eq!(found, Err(expected), "{actor} {version}");
        }
    }
}

#[test]
fn a_member_who_is_not_there_cannot_be_changed() {
    for actor in [OWNER, ADMIN] {
        for change in [
            replace(NOBODY, Role::Professional, None),
            TeamChange::Remove(user(NOBODY)),
        ] {
            assert_eq!(check(actor, &change), Err(TeamError::UnknownMember));
        }
    }
}

#[test]
fn a_member_is_linked_to_a_free_professional_of_the_business() {
    let add = |n: u128| {
        TeamChange::Add(TeamMember {
            staff: Some(staff(n)),
            ..member(20, Role::Professional)
        })
    };
    let link = |n: u128, to: u128, role| replace(n, role, Some(staff(to)));
    let (taken, unknown) = (Err(TeamError::StaffTaken), Err(TeamError::UnknownStaff));
    for (change, expected) in [
        (add(FREE), Ok(())),
        (add(LINKED), taken),
        (add(NOBODY), unknown),
        (link(OWNER, FREE, Role::Owner), Ok(())),
        (link(OWNER, LINKED, Role::Owner), taken),
        (link(ADMIN, FREE, Role::Admin), Ok(())),
        (link(SECOND_PROFESSIONAL, LINKED, Role::Admin), taken),
        (link(SECOND_PROFESSIONAL, NOBODY, Role::Admin), unknown),
        // Whoever has the link may keep it or take another one.
        (link(PROFESSIONAL, LINKED, Role::Professional), Ok(())),
        (link(PROFESSIONAL, LINKED, Role::Admin), Ok(())),
        (link(PROFESSIONAL, FREE, Role::Professional), Ok(())),
    ] {
        assert_eq!(check(OWNER, &change), expected, "{change:?}");
    }
}

#[test]
fn an_email_is_a_member_once() {
    for actor in [OWNER, ADMIN] {
        // Also with everything else of the first request repeated.
        let again = TeamMember {
            id: user(20),
            staff: Some(staff(LINKED)),
            ..member(PROFESSIONAL, Role::Professional)
        };
        let found = check(actor, &TeamChange::Add(again));
        assert_eq!(found, Err(TeamError::AlreadyMember));
    }
}

#[test]
fn a_full_team_takes_nobody_else_and_still_changes() {
    let max = Collection::Members.max();
    let of = |size: usize| {
        let size = u128::try_from(size).expect("size");
        let mut members = vec![member(OWNER, Role::Owner)];
        members.extend((1_000..999 + size).map(|n| member(n, Role::Professional)));
        Team::new(1, members)
    };
    let add = TeamChange::Add(member(20, Role::Professional));
    let check = |team: &Team, change| team.check(user(OWNER), 1, change, &[]);
    assert_eq!(check(&of(max - 1), &add), Ok(()));
    let full = of(max);
    assert_eq!(full.members().len(), max);
    let refused = TeamError::Limit(LimitError::Full(Collection::Members));
    assert_eq!(check(&full, &add), Err(refused));
    let promote = replace(1_000, Role::Admin, None);
    assert_eq!(check(&full, &promote), Ok(()));
    assert_eq!(check(&full, &TeamChange::Remove(user(1_000))), Ok(()));
}

#[test]
fn debug_output_never_shows_an_email() {
    let shown = format!("{:?} {:?}", team(), TeamChange::Add(member(1, Role::Admin)));
    assert!(!shown.contains("salon"), "{shown}");
}

/// What every change to the business needs, whatever it changes.
#[test]
fn a_manager_with_the_current_version_may_change_the_business() {
    use TeamError::{Forbidden, NotAMember, StaleVersion};
    for (actor, current, stale) in [
        (OWNER, Ok(Role::Owner), StaleVersion),
        (ADMIN, Ok(Role::Admin), StaleVersion),
        // Without the right, the version makes no difference.
        (PROFESSIONAL, Err(Forbidden), Forbidden),
        (NOBODY, Err(NotAMember), NotAMember),
    ] {
        let check = |version| team().check_manager(user(actor), version);
        assert_eq!(check(7), current, "{actor}");
        assert_eq!(check(6), Err(stale), "{actor}");
        assert_eq!(check(8), Err(stale), "{actor}");
    }
}
