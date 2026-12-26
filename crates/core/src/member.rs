//! Who may act on the panel of a business, and what each role allows.
//!
//! A member is an email with a role in one business. Whoever controls the
//! email is the member ([`crate::sign_in`]); the same email may be a member of
//! several businesses.

#[cfg(test)]
mod tests;

use crate::business::{DisplayName, Slug};
use crate::customer::{CustomerError, EmailAddress};
use crate::ids::{StaffId, TenantId, UserId};

/// The email of a member, in lower case: `Ana@Example.com` and
/// `ana@example.com` are the same member. `Debug` never shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberEmail(EmailAddress);

impl MemberEmail {
    /// Validates and normalises an address.
    ///
    /// # Errors
    /// [`CustomerError::InvalidEmail`].
    pub fn new(raw: &str) -> Result<Self, CustomerError> {
        EmailAddress::new(&raw.to_lowercase()).map(Self)
    }

    /// The normalised address.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// The address to write to.
    #[must_use]
    pub const fn address(&self) -> &EmailAddress {
        &self.0
    }
}

/// Something the panel lets a member do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    /// See and change the agenda of the professional the member is.
    OwnAgenda,
    /// Everything about the business but its admins and its owner: every
    /// agenda, the services, the staff, the settings.
    ManageBusiness,
    /// Name and remove admins.
    NameAdmins,
    /// Offer the ownership to somebody else.
    OfferOwnership,
}

/// A stored role that this version does not know.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("unknown role")]
pub struct UnknownRole;

/// What a member is in one business. There is exactly one owner at most.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Whoever the business belongs to: everything.
    Owner,
    /// Manages the business for the owner.
    Admin,
    /// Works there: only their own agenda.
    Professional,
}

impl Role {
    /// Every role, from the one that may do the most.
    pub const ALL: [Self; 3] = [Self::Owner, Self::Admin, Self::Professional];

    /// The stable name, stored and sent to the panel.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Admin => "admin",
            Self::Professional => "professional",
        }
    }

    /// Reads [`Role::as_str`].
    ///
    /// # Errors
    /// [`UnknownRole`].
    pub fn parse(name: &str) -> Result<Self, UnknownRole> {
        Self::ALL
            .into_iter()
            .find(|role| role.as_str() == name)
            .ok_or(UnknownRole)
    }

    /// Whether the role includes the permission.
    #[must_use]
    pub const fn allows(self, permission: Permission) -> bool {
        match self {
            Self::Owner => true,
            Self::Admin => !matches!(
                permission,
                Permission::NameAdmins | Permission::OfferOwnership
            ),
            Self::Professional => matches!(permission, Permission::OwnAgenda),
        }
    }
}

/// A member of a business, as the panel sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Membership {
    /// The business.
    pub tenant: TenantId,
    /// The member. The same email has another one in another business.
    pub member: UserId,
    /// The role there.
    pub role: Role,
    /// The professional the member is, if any.
    pub staff: Option<StaffId>,
    /// The address of the business.
    pub slug: Slug,
    /// The name of the business.
    pub business: DisplayName,
}

impl Membership {
    /// Whether the member may see and change the agenda of a professional.
    #[must_use]
    pub fn may_use_agenda_of(&self, staff: StaffId) -> bool {
        self.role.allows(Permission::ManageBusiness)
            || (self.role.allows(Permission::OwnAgenda) && self.staff == Some(staff))
    }
}

/// A member to store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewMember {
    /// The business.
    pub tenant: TenantId,
    /// A fresh random identifier.
    pub member: UserId,
    /// Who.
    pub email: MemberEmail,
    /// The role.
    pub role: Role,
    /// The professional the member is, if any.
    pub staff: Option<StaffId>,
}
