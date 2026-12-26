//! The members of a business, changed from its panel and by the operator.

use tempro_core::{
    Collection, ConfigurationChange, LimitError, NewMember, Role, StaffId, StorageError,
    TeamChange, TeamError, TenantId, UserId,
};
use uuid::Uuid;

use super::support::business::{business, change, configuration, professional};
use super::support::panel::{
    OWNER, answers, asks, email, issue, member, opens, sent, session, sign_in,
};
use super::support::team::{
    ADMIN, PROFESSIONAL, Staffed, adds, change_team, replaces, staffed, team,
};
use super::support::{Store, add_staff, fixture, now};

const NEW: &str = "new@salon.example";

fn refused(error: TeamError) -> StorageError {
    StorageError::Team(error)
}

/// The versions the bookings look at.
async fn staff_versions<S: Store>(store: &S, s: &Staffed) -> Vec<u64> {
    let mut versions = Vec::new();
    for member in &s.business.fixture.staff {
        let version = store.config_version(s.tenant, member.staff).await;
        versions.push(version.expect("version"));
    }
    versions
}

pub(super) async fn every_change_to_the_members_is_stored<S: Store>(store: S) {
    let s = staffed(&store, 2).await;
    let other = staffed(&store, 1).await;
    let theirs = team(&store, other.tenant).await;
    let bookings = staff_versions(&store, &s).await;
    let (first, second) = (s.business.fixture.id(0), s.business.fixture.id(1));
    // An inactive professional may still sign in.
    let mut away = professional(second, "Luis", &[]);
    away.active = false;
    let away = ConfigurationChange::ReplaceProfessional(away);
    change(&store, s.tenant, away).await;
    let bookings = [bookings[0], bookings[1] + 1];

    let listed = async || {
        let team = team(&store, s.tenant).await;
        let members = team.members().iter();
        members
            .map(|m| (m.email.as_str().to_owned(), m.role, m.staff))
            .collect::<Vec<_>>()
    };
    let row = |address: &str, role, staff| (address.to_owned(), role, staff);
    let add = adds(NEW, Role::Professional, Some(first));
    let TeamChange::Add(new) = &add else {
        unreachable!("it adds");
    };
    let new = new.id;
    let steps = [
        (
            add,
            vec![
                row(OWNER, Role::Owner, None),
                row(ADMIN, Role::Admin, None),
                row(NEW, Role::Professional, Some(first)),
                row(PROFESSIONAL, Role::Professional, None),
            ],
        ),
        (
            replaces(new, Role::Admin, Some(second)),
            vec![
                row(OWNER, Role::Owner, None),
                row(ADMIN, Role::Admin, None),
                row(NEW, Role::Admin, Some(second)),
                row(PROFESSIONAL, Role::Professional, None),
            ],
        ),
        (
            // The one the other left.
            replaces(s.owner, Role::Owner, Some(first)),
            vec![
                row(OWNER, Role::Owner, Some(first)),
                row(ADMIN, Role::Admin, None),
                row(NEW, Role::Admin, Some(second)),
                row(PROFESSIONAL, Role::Professional, None),
            ],
        ),
        (
            replaces(new, Role::Admin, None),
            vec![
                row(OWNER, Role::Owner, Some(first)),
                row(ADMIN, Role::Admin, None),
                row(NEW, Role::Admin, None),
                row(PROFESSIONAL, Role::Professional, None),
            ],
        ),
        (
            TeamChange::Remove(s.admin),
            vec![
                row(OWNER, Role::Owner, Some(first)),
                row(NEW, Role::Admin, None),
                row(PROFESSIONAL, Role::Professional, None),
            ],
        ),
    ];
    for (step, expected) in steps {
        let before = team(&store, s.tenant).await.version();
        let changed = store.change_team(s.tenant, s.owner, before, step.clone());
        let changed = changed.await.expect("change");
        assert_eq!(changed.version, before + 1, "{step:?}");
        assert_eq!(changed.affected_appointments, 0);
        assert_eq!(listed().await, expected, "{step:?}");
        let version = team(&store, s.tenant).await.version();
        assert_eq!(version, before + 1);
        // One version for everything the panel changes.
        assert_eq!(configuration(&store, s.tenant).await.version, version);
        // No booking has to start again.
        assert_eq!(staff_versions(&store, &s).await, bookings, "{step:?}");
    }
    let found = store.memberships(email(NEW)).await.expect("memberships");
    assert_eq!((found[0].member, found[0].role), (new, Role::Admin));
    assert_eq!(team(&store, other.tenant).await, theirs);
}

/// `tempro owner add` and the demo.
pub(super) async fn the_operator_adds_members_in_turn_with_the_panel<S: Store>(store: S) {
    let b = business(&store, 1).await;
    let (tenant, staff) = (b.fixture.tenant, b.fixture.id(0));
    let before = configuration(&store, tenant).await.version;
    let owner = NewMember {
        staff: Some(staff),
        ..member(tenant, OWNER, Role::Owner)
    };
    store.add_member(owner).await.expect("owner");
    assert_eq!(team(&store, tenant).await.version(), before + 1);
    let bookings = store.config_version(tenant, staff).await;
    assert_eq!(bookings, Ok(b.fixture.staff[0].config_version));

    let twin = NewMember {
        staff: Some(staff),
        ..member(tenant, ADMIN, Role::Admin)
    };
    for (member, expected) in [
        (twin, refused(TeamError::StaffTaken)),
        (
            member(tenant, OWNER, Role::Admin),
            StorageError::AlreadyMember,
        ),
        (
            member(tenant, ADMIN, Role::Owner),
            StorageError::OwnerExists,
        ),
    ] {
        assert_eq!(store.add_member(member).await, Err(expected));
    }
    let after = team(&store, tenant).await;
    assert_eq!((after.version(), after.members().len()), (before + 1, 1));
}

pub(super) async fn without_settings_only_the_operator_adds_members<S: Store>(store: S) {
    let bare = fixture(&store, 1).await.tenant;
    let owner = member(bare, OWNER, Role::Owner);
    store.add_member(owner.clone()).await.expect("owner");
    let nowhere = TenantId::new(Uuid::new_v4());
    for tenant in [bare, nowhere] {
        assert_eq!(store.load_team(tenant).await, Ok(None));
        let add = adds(NEW, Role::Admin, None);
        let missing = store.change_team(tenant, owner.member, 0, add).await;
        assert_eq!(missing, Err(StorageError::NotFound));
    }
}

/// Every refusal, and nothing written by any.
pub(super) async fn refused_changes_to_the_members_write_nothing<S: Store>(store: S) {
    let s = staffed(&store, 2).await;
    let other = staffed(&store, 1).await;
    let theirs = team(&store, other.tenant).await;
    let (taken, free) = (s.business.fixture.id(0), s.business.fixture.id(1));
    let link = replaces(s.professional, Role::Professional, Some(taken));
    let linked = change_team(&store, s.tenant, s.owner, link).await;
    linked.expect("link");
    // Registered by the operator, but never configured.
    let hidden = add_staff(&store, s.tenant).await.staff;
    let nobody = UserId::new(Uuid::new_v4());
    let staff = |id: StaffId| adds(NEW, Role::Professional, Some(id));
    let before = team(&store, s.tenant).await;

    for (actor, step, expected) in [
        (s.professional, staff(free), refused(TeamError::Forbidden)),
        (
            s.admin,
            adds(NEW, Role::Admin, None),
            refused(TeamError::Forbidden),
        ),
        (
            s.admin,
            TeamChange::Remove(s.owner),
            refused(TeamError::Forbidden),
        ),
        (
            s.owner,
            TeamChange::Remove(s.owner),
            refused(TeamError::OwnerStays),
        ),
        (
            s.owner,
            replaces(s.admin, Role::Owner, None),
            refused(TeamError::RoleNotGiven),
        ),
        // Somebody of another business, as whoever asks and as the target.
        (other.owner, staff(free), refused(TeamError::NotAMember)),
        (nobody, staff(free), refused(TeamError::NotAMember)),
        (
            s.owner,
            TeamChange::Remove(other.admin),
            refused(TeamError::UnknownMember),
        ),
        (
            s.owner,
            replaces(other.admin, Role::Professional, None),
            refused(TeamError::UnknownMember),
        ),
        (s.owner, staff(taken), refused(TeamError::StaffTaken)),
        (s.owner, staff(hidden), refused(TeamError::UnknownStaff)),
        (
            s.owner,
            staff(other.business.fixture.id(0)),
            refused(TeamError::UnknownStaff),
        ),
        (
            s.owner,
            adds("ADMIN@salon.example", Role::Admin, None),
            StorageError::AlreadyMember,
        ),
    ] {
        let found = change_team(&store, s.tenant, actor, step.clone()).await;
        assert_eq!(found, Err(expected), "{step:?}");
        assert_eq!(team(&store, s.tenant).await, before, "{step:?}");
    }
    for version in [0, before.version() - 1, before.version() + 1, u64::MAX] {
        let stale = store.change_team(s.tenant, s.owner, version, staff(free));
        assert_eq!(stale.await, Err(StorageError::StaleVersion));
    }
    let mut twin = staff(free);
    if let TeamChange::Add(member) = &mut twin {
        member.id = s.admin;
    }
    let used = change_team(&store, s.tenant, s.owner, twin).await;
    assert!(matches!(used, Err(StorageError::InvalidRequest(_))));
    assert_eq!(team(&store, s.tenant).await, before);
    assert_eq!(team(&store, other.tenant).await, theirs);
}

/// Two owners at two browsers.
pub(super) async fn of_the_member_changes_based_on_one_version_one_wins<S: Store>(store: S) {
    let s = staffed(&store, 1).await;
    for round in 0..5 {
        let before = team(&store, s.tenant).await;
        let tasks: Vec<_> = (0..8)
            .map(|n| {
                let (store, tenant, owner) = (store.clone(), s.tenant, s.owner);
                let (version, address) = (before.version(), format!("r{round}n{n}@salon.example"));
                let add = adds(&address, Role::Professional, None);
                tokio::spawn(async move { store.change_team(tenant, owner, version, add).await })
            })
            .collect();
        let mut won = 0;
        for task in tasks {
            match task.await.expect("task") {
                Ok(changed) => {
                    assert_eq!(changed.version, before.version() + 1);
                    won += 1;
                }
                Err(error) => assert_eq!(error, StorageError::StaleVersion),
            }
        }
        assert_eq!(won, 1);
        let after = team(&store, s.tenant).await;
        assert_eq!(after.members().len(), before.members().len() + 1);
    }
}

/// The admin even guesses the version that the change of the owner makes.
pub(super) async fn nobody_acts_with_a_role_they_no_longer_have<S: Store>(store: S) {
    for round in 0..10 {
        let s = staffed(&store, 0).await;
        let version = team(&store, s.tenant).await.version();
        let (demotes, gone) = if round % 2 == 0 {
            let demotes = replaces(s.admin, Role::Professional, None);
            (demotes, TeamError::Forbidden)
        } else {
            (TeamChange::Remove(s.admin), TeamError::NotAMember)
        };
        let (owner, admin) = (store.clone(), store.clone());
        let demoting =
            tokio::spawn(
                async move { owner.change_team(s.tenant, s.owner, version, demotes).await },
            );
        let acting = tokio::spawn(async move {
            let add = adds(NEW, Role::Professional, None);
            admin.change_team(s.tenant, s.admin, version + 1, add).await
        });
        assert!(demoting.await.expect("task").is_ok());
        let acted = acting.await.expect("task");
        // Too early for the version, or too late for the role.
        let expected = [Err(StorageError::StaleVersion), Err(refused(gone))];
        assert!(expected.contains(&acted), "{acted:?}");

        // Afterwards it is always the role, whatever the version.
        for version in [version, version + 1] {
            let add = adds(NEW, Role::Professional, None);
            let late = store.change_team(s.tenant, s.admin, version, add).await;
            assert_eq!(late, Err(refused(gone)));
        }
        let members = team(&store, s.tenant).await;
        assert!(members.members().iter().all(|m| m.email != email(NEW)));
    }
}

/// The operator gives no version, so only the turns keep this true.
pub(super) async fn simultaneous_links_to_one_professional_make_one<S: Store>(store: S) {
    let b = business(&store, 1).await;
    let (tenant, staff) = (b.fixture.tenant, Some(b.fixture.id(0)));
    let tasks: Vec<_> = (0..8)
        .map(|n| {
            let store = store.clone();
            let new = member(tenant, &format!("m{n}@salon.example"), Role::Admin);
            tokio::spawn(async move { store.add_member(NewMember { staff, ..new }).await })
        })
        .collect();
    let mut linked = 0;
    for task in tasks {
        match task.await.expect("task") {
            Ok(()) => linked += 1,
            Err(error) => assert_eq!(error, refused(TeamError::StaffTaken)),
        }
    }
    assert_eq!(linked, 1);
    assert_eq!(team(&store, tenant).await.members().len(), 1);
}

pub(super) async fn a_full_team_takes_no_more<S: Store>(store: S) {
    let s = staffed(&store, 0).await;
    for n in 4..Collection::Members.max() {
        let one = member(s.tenant, &format!("m{n}@salon.example"), Role::Professional);
        store.add_member(one).await.expect("member");
    }
    let add = |address| adds(address, Role::Professional, None);
    let last = change_team(&store, s.tenant, s.admin, add("last@salon.example")).await;
    last.expect("the last one");
    let full = change_team(&store, s.tenant, s.admin, add(NEW)).await;
    let error = LimitError::Full(Collection::Members);
    assert_eq!(full, Err(StorageError::LimitExceeded(error)));
    // Room for another one.
    let remove = TeamChange::Remove(s.professional);
    let removed = change_team(&store, s.tenant, s.admin, remove).await;
    removed.expect("remove");
    let added = change_team(&store, s.tenant, s.admin, add(NEW)).await;
    added.expect("add");
}

/// The session belongs to the email, which may have other businesses.
pub(super) async fn a_removed_member_keeps_a_session_that_opens_nothing<S: Store>(store: S) {
    let s = staffed(&store, 0).await;
    let elsewhere = business(&store, 0).await.fixture.tenant;
    let same = member(elsewhere, ADMIN, Role::Owner);
    store.add_member(same).await.expect("elsewhere");
    for (n, address) in [(1, ADMIN), (2, PROFESSIONAL)] {
        sign_in(&store, n, s.tenant, address, now()).await;
    }
    // Two codes on their way, and one that is still to be written.
    sent(&store, 3, s.tenant, asks(3, PROFESSIONAL, now())).await;
    for removed in [s.admin, s.professional] {
        let remove = TeamChange::Remove(removed);
        let removed = change_team(&store, s.tenant, s.owner, remove).await;
        removed.expect("remove");
    }

    let found = store.find_session(session(1), now()).await;
    let found = found.expect("session").map(|live| live.email);
    assert_eq!(found, Some(email(ADMIN)));
    let left = store.memberships(email(ADMIN)).await.expect("left");
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].tenant, elsewhere);
    assert_eq!(store.memberships(email(PROFESSIONAL)).await, Ok(vec![]));

    // A member of nothing: neither the code nor another one opens anything.
    let late = opens(&store, answers(3, "123456", now())).await;
    assert_eq!(late, Ok(false));
    assert_eq!(store.find_session(session(3), now()).await, Ok(None));
    let asked = store.request_code(asks(4, PROFESSIONAL, now())).await;
    asked.expect("the same answer as ever");
    let written = store.issue_code(issue(4, s.tenant, "123456", now())).await;
    assert_eq!(written, Ok(None));
}
