//! Port for the transfers of the ownership of a business. Apart from
//! [`MemberStore`](crate::MemberStore), which adds the first owner of a business
//! and never another one.
//!
//! Every write but [`OwnershipStore::forget_transfer`] takes turns with all the
//! other changes to the configuration, those to the members included, and is
//! decided with [`Ownership`](crate::Ownership) on what is stored once it has
//! its turn.

use core::future::Future;

use jiff::Timestamp;

use super::StorageError;
use crate::business::{DisplayName, Locale};
use crate::configuration::ConfigurationSaved;
use crate::ids::{JobId, TenantId, TransferId, UserId};
use crate::job::NewJob;
use crate::member::MemberEmail;
use crate::ownership::{
    OpenTransfer, OwnershipEmail, OwnershipOffer, PreviousOwner, TransferParties,
};

/// The owner offers the ownership.
#[derive(Debug, Clone)]
pub struct OfferOwnership {
    /// The business.
    pub tenant: TenantId,
    /// The offer. Its owner is whoever asks.
    pub offer: OwnershipOffer,
    /// When they signed in.
    pub signed_in: Timestamp,
    /// The current instant.
    pub now: Timestamp,
    /// [`offer_jobs`](crate::offer_jobs), or none when no email can be sent.
    pub jobs: Vec<NewJob>,
}

/// The recipient accepts an offer.
#[derive(Debug, Clone)]
pub struct AcceptOwnership {
    /// The business.
    pub tenant: TenantId,
    /// Whoever asks.
    pub actor: UserId,
    /// The offer they saw.
    pub transfer: TransferId,
    /// When they signed in.
    pub signed_in: Timestamp,
    /// The current instant.
    pub now: Timestamp,
    /// [`handover_jobs`](crate::handover_jobs), or none when no email can be
    /// sent.
    pub jobs: Vec<NewJob>,
}

/// Whoever runs the server hands a business over.
#[derive(Debug, Clone)]
pub struct HandOverOwnership {
    /// The business.
    pub tenant: TenantId,
    /// A fresh random identifier.
    pub transfer: TransferId,
    /// The new owner, a member or not.
    pub email: MemberEmail,
    /// A fresh random identifier, for a new owner who is not a member.
    pub member: UserId,
    /// What the owner does.
    pub previous_owner: PreviousOwner,
    /// The current instant.
    pub now: Timestamp,
    /// As in [`AcceptOwnership`].
    pub jobs: Vec<NewJob>,
}

/// A job is about to send an email about a transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OwnershipNoticeRequest {
    /// The business of the job.
    pub tenant: TenantId,
    /// The transfer.
    pub transfer: TransferId,
    /// The email.
    pub email: OwnershipEmail,
    /// The current instant.
    pub now: Timestamp,
}

/// A job is about to forget a transfer that is done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ForgetTransfer {
    /// The business of the job.
    pub tenant: TenantId,
    /// The transfer.
    pub transfer: TransferId,
    /// A fresh random identifier, for the job that tries again.
    pub next: JobId,
    /// The current instant.
    pub now: Timestamp,
}

/// What an email about a transfer says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnershipNotice {
    /// Whom it is about, one of whom gets it.
    pub parties: TransferParties,
    /// The name of the business.
    pub business: DisplayName,
    /// The language of the business.
    pub locale: Locale,
}

/// The transfers.
pub trait OwnershipStore: Send + Sync {
    /// The open offer, if `member` is one of the two it is about.
    ///
    /// # Errors
    /// [`StorageError::Corrupt`] or a backend failure.
    fn find_transfer(
        &self,
        tenant: TenantId,
        member: UserId,
        now: Timestamp,
    ) -> impl Future<Output = Result<Option<OpenTransfer>, StorageError>> + Send;

    /// Stores an offer and its jobs, if
    /// [`Ownership::check_offer`](crate::Ownership::check_offer) accepts it.
    /// Replaces one that is not open any more.
    ///
    /// # Errors
    /// [`StorageError::NotFound`] without settings, any
    /// [`OwnershipError`](crate::OwnershipError) as a [`StorageError`], or a
    /// backend failure. Nothing is written then.
    fn offer_ownership(
        &self,
        request: OfferOwnership,
    ) -> impl Future<Output = Result<OpenTransfer, StorageError>> + Send;

    /// Removes an offer, if
    /// [`Ownership::check_close`](crate::Ownership::check_close) lets `actor`.
    ///
    /// # Errors
    /// As [`OwnershipStore::offer_ownership`].
    fn close_transfer(
        &self,
        tenant: TenantId,
        actor: UserId,
        transfer: TransferId,
        now: Timestamp,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    /// Makes the recipient the owner, if
    /// [`Ownership::accept`](crate::Ownership::accept) lets them, and stores the
    /// jobs. Bumps the version of the configuration, but that of no
    /// professional. With jobs it keeps the addresses of both for them, until
    /// [`OwnershipStore::forget_transfer`].
    ///
    /// # Errors
    /// As [`OwnershipStore::offer_ownership`].
    fn accept_ownership(
        &self,
        request: AcceptOwnership,
    ) -> impl Future<Output = Result<ConfigurationSaved, StorageError>> + Send;

    /// Makes `email` the owner on behalf of the operator, with
    /// [`Ownership::hand_over`](crate::Ownership::hand_over), and removes any
    /// offer. The rest is as in [`OwnershipStore::accept_ownership`].
    ///
    /// # Errors
    /// As [`OwnershipStore::offer_ownership`].
    fn hand_over_ownership(
        &self,
        request: HandOverOwnership,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    /// What an email has to say. `None` when it is not to be sent: its offer is
    /// not open any more, or its transfer is forgotten.
    ///
    /// # Errors
    /// [`StorageError::Corrupt`] or a backend failure.
    fn ownership_notice(
        &self,
        request: OwnershipNoticeRequest,
    ) -> impl Future<Output = Result<Option<OwnershipNotice>, StorageError>> + Send;

    /// Removes a transfer that is done, and the addresses with it. One that is
    /// only offered stays. While a notice of it is unfinished, and until
    /// [`TRANSFER_KEPT_MAX`](crate::TRANSFER_KEPT_MAX), it stores another job
    /// to forget it instead and returns when that one runs
    /// ([`forget_later`](crate::forget_later)).
    ///
    /// Takes no turn: whether a notice is finished never goes back, and nothing
    /// else changes such a transfer.
    ///
    /// # Errors
    /// [`StorageError::Corrupt`] or a backend failure.
    fn forget_transfer(
        &self,
        request: ForgetTransfer,
    ) -> impl Future<Output = Result<Option<Timestamp>, StorageError>> + Send;
}
