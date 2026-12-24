//! The JSON of the members. Nothing here has a `Debug`: emails stay out of the
//! logs.

use serde::{Deserialize, Serialize};
use tempro_core::{MemberEmail, Role, StaffId, Team, TeamChange, TeamMember, UserId};
use uuid::Uuid;

use crate::error::ApiError;

// ---------------------------------------------------------------- requests

/// `staff_id` may be `null` but not absent: a client that forgets it would
/// unlink the professional without knowing.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NewMemberBody {
    email: String,
    role: String,
    #[serde(deserialize_with = "Option::deserialize")]
    staff_id: Option<Uuid>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct MemberBody {
    role: String,
    #[serde(deserialize_with = "Option::deserialize")]
    staff_id: Option<Uuid>,
}

fn role_of(name: &str) -> Result<Role, ApiError> {
    Role::parse(name).map_err(|_| ApiError::INVALID_ROLE)
}

impl NewMemberBody {
    pub(super) fn into_member(self, id: UserId) -> Result<TeamMember, ApiError> {
        Ok(TeamMember {
            id,
            email: MemberEmail::new(&self.email)?,
            role: role_of(&self.role)?,
            staff: self.staff_id.map(StaffId::new),
        })
    }
}

impl MemberBody {
    pub(super) fn into_change(self, member: UserId) -> Result<TeamChange, ApiError> {
        Ok(TeamChange::Replace {
            member,
            role: role_of(&self.role)?,
            staff: self.staff_id.map(StaffId::new),
        })
    }
}

// --------------------------------------------------------------- responses

#[derive(Serialize)]
struct MemberDto {
    id: Uuid,
    email: String,
    role: &'static str,
    staff_id: Option<Uuid>,
}

#[derive(Serialize)]
pub(super) struct TeamDto {
    version: u64,
    members: Vec<MemberDto>,
}

impl TeamDto {
    pub(super) fn new(team: &Team) -> Self {
        let member = |member: &TeamMember| MemberDto {
            id: member.id.as_uuid(),
            email: member.email.as_str().to_owned(),
            role: member.role.as_str(),
            staff_id: member.staff.map(|staff| staff.as_uuid()),
        };
        Self {
            version: team.version(),
            members: team.members().iter().map(member).collect(),
        }
    }
}
