//! The members of a business, changed as its panel does.

use tempro_core::{
    ConfigurationSaved, MemberStore, Role, StaffId, StorageError, Team, TeamChange, TeamMember,
    TenantId, UserId,
};
use uuid::Uuid;

use super::Store;
use super::business::{Configured, business};
use super::panel::{OWNER, email, member};

pub const ADMIN: &str = "admin@salon.example";
pub const PROFESSIONAL: &str = "pro@salon.example";

/// A configured business with a member of each role. None is linked to a
/// professional.
#[derive(Debug, Clone)]
pub struct Staffed {
    pub business: Configured,
    pub tenant: TenantId,
    pub owner: UserId,
    pub admin: UserId,
    pub professional: UserId,
}

pub async fn staffed<S: Store>(store: &S, staff: usize) -> Staffed {
    let business = business(store, staff).await;
    let tenant = business.fixture.tenant;
    let mut ids = Vec::new();
    for (address, role) in [
        (OWNER, Role::Owner),
        (ADMIN, Role::Admin),
        (PROFESSIONAL, Role::Professional),
    ] {
        let member = member(tenant, address, role);
        ids.push(member.member);
        store.add_member(member).await.expect("member");
    }
    Staffed {
        business,
        tenant,
        owner: ids[0],
        admin: ids[1],
        professional: ids[2],
    }
}

pub async fn team<S: MemberStore>(store: &S, tenant: TenantId) -> Team {
    let loaded = store.load_team(tenant).await;
    loaded.expect("load").expect("configured")
}

/// Adds somebody new.
pub fn adds(address: &str, role: Role, staff: Option<StaffId>) -> TeamChange {
    TeamChange::Add(TeamMember {
        id: UserId::new(Uuid::new_v4()),
        email: email(address),
        role,
        staff,
    })
}

pub fn replaces(member: UserId, role: Role, staff: Option<StaffId>) -> TeamChange {
    TeamChange::Replace {
        member,
        role,
        staff,
    }
}

/// Makes one change based on the version stored now.
pub async fn change_team<S: MemberStore>(
    store: &S,
    tenant: TenantId,
    actor: UserId,
    change: TeamChange,
) -> Result<ConfigurationSaved, StorageError> {
    let version = team(store, tenant).await.version();
    store.change_team(tenant, actor, version, change).await
}
