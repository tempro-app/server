//! The JSON of the transfers. Nothing here has a `Debug`: emails stay out of
//! the logs.

use serde::{Deserialize, Serialize};
use tempro_core::{OpenTransfer, PreviousOwner, UserId};
use uuid::Uuid;

use crate::error::ApiError;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct OfferBody {
    member_id: Uuid,
    previous_owner: String,
}

impl OfferBody {
    /// The recipient, and what the owner does.
    pub(super) fn parse(&self) -> Result<(UserId, PreviousOwner), ApiError> {
        let previous = PreviousOwner::parse(&self.previous_owner);
        let previous = previous.ok_or(ApiError::INVALID_REQUEST)?;
        Ok((UserId::new(self.member_id), previous))
    }
}

#[derive(Serialize)]
struct OpenDto {
    id: Uuid,
    member_id: Uuid,
    email: String,
    previous_owner: &'static str,
    requested_at: String,
    expires_at: String,
}

/// `null` when there is none, or none that whoever asks may know of.
#[derive(Serialize)]
pub(super) struct TransferDto {
    transfer: Option<OpenDto>,
}

impl TransferDto {
    pub(super) fn new(open: Option<&OpenTransfer>) -> Self {
        let transfer = open.map(|OpenTransfer { offer, recipient }| OpenDto {
            id: offer.id.as_uuid(),
            member_id: offer.recipient.as_uuid(),
            email: recipient.as_str().to_owned(),
            previous_owner: offer.previous_owner.as_str(),
            requested_at: offer.requested.to_string(),
            expires_at: offer.expires.to_string(),
        });
        Self { transfer }
    }
}
