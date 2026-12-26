//! The members of a business, and who may change them.
//!
//! Owners and admins manage them from the panel. Only the owner names and
//! removes admins. There is one owner, and none of these changes makes it
//! another one: that is a transfer ([`crate::ownership`]).

#[cfg(test)]
mod tests;

use crate::configuration::{Collection, LimitError};
use crate::ids::{StaffId, UserId};
use crate::member::{MemberEmail, Permission, Role};

/// A member, as those who manage the business see them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamMember {
    /// The member.
    pub id: UserId,
    /// Who. It never changes: another email is another member.
    pub email: MemberEmail,
    /// The role.
    pub role: Role,
    /// The professional the member is, if any.
    pub staff: Option<StaffId>,
}

/// Every member of a business, read at one instant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Team {
    version: u64,
    members: Vec<TeamMember>,
}

/// One change to the members of a business.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TeamChange {
    /// Adds a member, with a fresh random identifier.
    Add(TeamMember),
    /// Replaces everything about a member but the email.
    Replace {
        /// The member.
        member: UserId,
        /// The new role, or the same one.
        role: Role,
        /// The professional the member is from now on, if any.
        staff: Option<StaffId>,
    },
    /// Removes a member. Their sessions stay: they belong to the email, and
    /// open nothing here any more.
    Remove(UserId),
}

/// Why a [`TeamChange`] is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TeamError {
    /// Whoever asks for the change is no member, perhaps since a moment ago.
    #[error("whoever makes the change is not a member of the business")]
    NotAMember,
    /// The role of whoever asks for the change is not enough for it.
    #[error("the role does not allow the change")]
    Forbidden,
    /// Something changed since the version the change is based on.
    #[error("the members were read at another version")]
    StaleVersion,
    /// The member to change does not exist.
    #[error("unknown member")]
    UnknownMember,
    /// Nobody becomes the owner this way.
    #[error("the role of owner cannot be given")]
    RoleNotGiven,
    /// The owner cannot be removed or get another role this way.
    #[error("the owner stays the owner")]
    OwnerStays,
    /// The email is a member already.
    #[error("the email is already a member of the business")]
    AlreadyMember,
    /// The business shows no such professional.
    #[error("unknown professional of a member")]
    UnknownStaff,
    /// Another member is that professional.
    #[error("the professional is another member")]
    StaffTaken,
    /// There are as many as there may be.
    #[error(transparent)]
    Limit(#[from] LimitError),
}

impl Team {
    /// The members in the order they are listed: the owner, the admins and the
    /// professionals, each by email. `version` is that of the configuration.
    #[must_use]
    pub fn new(version: u64, mut members: Vec<TeamMember>) -> Self {
        members.sort_by(|a, b| {
            let place = |m: &TeamMember| Role::ALL.iter().position(|role| *role == m.role);
            (place(a), a.email.as_str()).cmp(&(place(b), b.email.as_str()))
        });
        Self { version, members }
    }

    /// What a change is based on.
    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }

    /// Everybody.
    #[must_use]
    pub fn members(&self) -> &[TeamMember] {
        &self.members
    }

    /// Whether `actor` may change the business, based on the version `based_on`
    /// of its configuration, and with which role. Like [`Team::check`], on what
    /// is stored when the change is written.
    ///
    /// # Errors
    /// [`TeamError::NotAMember`], [`TeamError::Forbidden`] or, only for who has
    /// the right, [`TeamError::StaleVersion`].
    pub fn check_manager(&self, actor: UserId, based_on: u64) -> Result<Role, TeamError> {
        let role = self.find(actor).ok_or(TeamError::NotAMember)?.role;
        ensure(
            role.allows(Permission::ManageBusiness),
            TeamError::Forbidden,
        )?;
        ensure(based_on == self.version, TeamError::StaleVersion)?;
        Ok(role)
    }

    /// Whether `actor` may make a change based on the version `based_on` to
    /// this team, of a business that shows these `professionals`.
    ///
    /// The whole decision, so it has to be made on what is stored when the
    /// change is written, not on what was read when it was asked for.
    ///
    /// # Errors
    /// [`TeamError`]. Without the right to manage the business it says nothing
    /// about the rest, and without the right to make this change nothing about
    /// whom it is for.
    pub fn check(
        &self,
        actor: UserId,
        based_on: u64,
        change: &TeamChange,
        professionals: &[StaffId],
    ) -> Result<(), TeamError> {
        let actor = self.check_manager(actor, based_on)?;
        match change {
            TeamChange::Add(new) => {
                check_roles(actor, None, Some(new.role))?;
                let known = self.members.iter().any(|m| m.email == new.email);
                ensure(!known, TeamError::AlreadyMember)?;
                Collection::Members.check_another(self.members.len())?;
                self.check_staff(new.id, new.staff, professionals)
            }
            TeamChange::Replace {
                member,
                role,
                staff,
            } => {
                let before = self.find(*member).ok_or(TeamError::UnknownMember)?;
                check_roles(actor, Some(before.role), Some(*role))?;
                self.check_staff(*member, *staff, professionals)
            }
            TeamChange::Remove(member) => {
                let before = self.find(*member).ok_or(TeamError::UnknownMember)?;
                check_roles(actor, Some(before.role), None)
            }
        }
    }

    /// The owner. A business has none until whoever runs the server adds one.
    pub(crate) fn owner(&self) -> Option<&TeamMember> {
        self.members.iter().find(|m| m.role == Role::Owner)
    }

    pub(crate) fn find(&self, id: UserId) -> Option<&TeamMember> {
        self.members.iter().find(|member| member.id == id)
    }

    /// Whether `member` may be the professional `staff`.
    fn check_staff(
        &self,
        member: UserId,
        staff: Option<StaffId>,
        professionals: &[StaffId],
    ) -> Result<(), TeamError> {
        let Some(staff) = staff else {
            return Ok(());
        };
        ensure(professionals.contains(&staff), TeamError::UnknownStaff)?;
        let mut others = self.members.iter().filter(|other| other.id != member);
        let taken = others.any(|other| other.staff == Some(staff));
        ensure(!taken, TeamError::StaffTaken)
    }
}

/// Whether `actor` may turn a member with the role `before` into one with the
/// role `after`. `None` is no member.
fn check_roles(actor: Role, before: Option<Role>, after: Option<Role>) -> Result<(), TeamError> {
    let above = matches!(before, Some(Role::Owner | Role::Admin)) || after == Some(Role::Admin);
    let allowed = !above || actor.allows(Permission::NameAdmins);
    ensure(allowed, TeamError::Forbidden)?;
    let (was, is) = (before == Some(Role::Owner), after == Some(Role::Owner));
    ensure(!was || is, TeamError::OwnerStays)?;
    ensure(was || !is, TeamError::RoleNotGiven)
}

fn ensure(holds: bool, error: TeamError) -> Result<(), TeamError> {
    if holds { Ok(()) } else { Err(error) }
}
