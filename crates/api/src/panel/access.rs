//! Who is asking, and what they may do in the business they ask about.
//!
//! Both are read from the database on every request: a session that ended and a
//! member who was removed or changed role take effect at once.

#[cfg(test)]
mod tests;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use tempro_core::{MemberEmail, Membership, Permission, StaffId, TenantId, UserId};

use super::{PanelApi, PanelStore};
use crate::business::extract::SlugPath;
use crate::error::ApiError;

/// Whoever has a live session.
pub(super) struct SignedIn(pub(super) MemberEmail);

impl<S: PanelStore> FromRequestParts<PanelApi<S>> for SignedIn {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, api: &PanelApi<S>) -> Result<Self, ApiError> {
        let session = api.cookies().session(&parts.headers);
        let session = session.ok_or(ApiError::NOT_SIGNED_IN)?;
        let email = api.store.find_session(session.hash(), api.clock.now());
        email.await?.map(Self).ok_or(ApiError::NOT_SIGNED_IN)
    }
}

/// A member acting on the business of `{slug}` in the path. Every endpoint of
/// `/v1/panel/businesses/{slug}` takes this and then asks for a permission, or
/// takes [`Managing`], which does both.
///
/// Without a session the answer is `401`. A business of somebody else is
/// `404`, like one that does not exist: a panel does not tell who its
/// neighbours are. So is one without settings, which has no slug yet, also for
/// its own members. A role that is not enough is `403`.
pub(super) struct Acting(pub(super) Membership);

impl<S: PanelStore> FromRequestParts<PanelApi<S>> for Acting {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, api: &PanelApi<S>) -> Result<Self, ApiError> {
        let SignedIn(email) = SignedIn::from_request_parts(parts, api).await?;
        let SlugPath(slug) = SlugPath::from_request_parts(parts, api).await?;
        let memberships = api.store.memberships(email).await?;
        let mut memberships = memberships.into_iter();
        let found = memberships.find(|membership| membership.slug.as_str() == slug);
        found.map(Self).ok_or(ApiError::BUSINESS_NOT_FOUND)
    }
}

impl Acting {
    /// # Errors
    /// [`ApiError::FORBIDDEN`].
    pub(super) fn require(&self, permission: Permission) -> Result<(), ApiError> {
        allowed(self.0.role.allows(permission))
    }

    /// # Errors
    /// [`ApiError::FORBIDDEN`] for the agenda of somebody else, unless the
    /// member manages the business.
    #[cfg_attr(not(test), expect(dead_code, reason = "for the agenda"))]
    pub(super) fn require_agenda_of(&self, staff: StaffId) -> Result<(), ApiError> {
        allowed(self.0.may_use_agenda_of(staff))
    }
}

/// The business a member with [`Permission::ManageBusiness`] acts on, and that
/// member. An extractor, so that nobody else learns what is wrong with their
/// request.
pub(super) struct Managing(pub(super) TenantId, pub(super) UserId);

impl<S: PanelStore> FromRequestParts<PanelApi<S>> for Managing {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, api: &PanelApi<S>) -> Result<Self, ApiError> {
        let acting = Acting::from_request_parts(parts, api).await?;
        acting.require(Permission::ManageBusiness)?;
        Ok(Self(acting.0.tenant, acting.0.member))
    }
}

fn allowed(allowed: bool) -> Result<(), ApiError> {
    if allowed {
        Ok(())
    } else {
        Err(ApiError::FORBIDDEN)
    }
}
