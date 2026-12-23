//! The JSON of the panel API.

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use tempro_core::{CODE_TTL, MemberEmail, Membership, SignInChallenge, SignInCode};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CodeBody {
    pub(super) email: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SignInBody {
    challenge: String,
    code: String,
}

impl SignInBody {
    /// `None` when either cannot be right.
    pub(super) fn parse(&self) -> Option<(SignInChallenge, SignInCode)> {
        let challenge = SignInChallenge::parse(&self.challenge)?;
        Some((challenge, SignInCode::parse(&self.code)?))
    }
}

#[derive(Serialize)]
pub(super) struct CodeSentDto {
    challenge: String,
    expires_at: String,
}

impl CodeSentDto {
    pub(super) fn new(challenge: &SignInChallenge, asked: Timestamp) -> Self {
        Self {
            challenge: challenge.reveal(),
            expires_at: asked
                .checked_add(CODE_TTL)
                .unwrap_or(Timestamp::MAX)
                .to_string(),
        }
    }
}

#[derive(Serialize)]
pub(super) struct SessionDto {
    email: String,
    businesses: Vec<MembershipDto>,
}

#[derive(Serialize)]
struct MembershipDto {
    slug: String,
    name: String,
    role: &'static str,
    staff_id: Option<Uuid>,
}

impl SessionDto {
    pub(super) fn new(email: &MemberEmail, memberships: &[Membership]) -> Self {
        let membership = |membership: &Membership| MembershipDto {
            slug: membership.slug.as_str().to_owned(),
            name: membership.business.as_str().to_owned(),
            role: membership.role.as_str(),
            staff_id: membership.staff.map(|staff| staff.as_uuid()),
        };
        Self {
            email: email.as_str().to_owned(),
            businesses: memberships.iter().map(membership).collect(),
        }
    }
}

#[derive(Serialize)]
pub(super) struct SignedOutDto {
    signed_in: bool,
}

impl SignedOutDto {
    pub(super) const fn new() -> Self {
        Self { signed_in: false }
    }
}
