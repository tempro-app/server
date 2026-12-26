//! Ports for the panel: signing in, sessions and the members of a business.
//!
//! Most of these calls start before any business is known, so they are not
//! scoped to one. What each reads is bound to the email or the secret it is
//! given.

use core::future::Future;

use jiff::{SignedDuration, Timestamp};

use super::StorageError;
use crate::business::Locale;
use crate::configuration::ConfigurationSaved;
use crate::customer::EmailAddress;
use crate::ids::{JobId, SignInId, TenantId, UserId};
use crate::member::{MemberEmail, Membership, NewMember};
use crate::sign_in::{SecretHash, SignInCode};
use crate::team::{Team, TeamChange};

/// Somebody asks for a code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeRequest {
    /// A fresh random identifier.
    pub id: SignInId,
    /// A fresh random identifier, for the job.
    pub job: JobId,
    /// The email they gave.
    pub email: MemberEmail,
    /// The hash of a fresh challenge.
    pub challenge: SecretHash,
    /// The hash of the device token of the browser, if it has one.
    pub device: Option<SecretHash>,
    /// The current instant.
    pub now: Timestamp,
}

/// The answer to a [`CodeRequest`]. It does not say whether the email is that
/// of a member, and must not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeOutcome {
    /// Stored. A member gets an email.
    Accepted,
    /// Too many codes were asked for. The last one is left as it was.
    TooMany {
        /// How long to wait.
        wait: SignedDuration,
    },
}

/// A code made by the job that emails it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeToIssue {
    /// The business of the job.
    pub tenant: TenantId,
    /// The request.
    pub request: SignInId,
    /// A fresh code. Storage only keeps its hash, so each attempt has its own
    /// and only that of the last one works.
    pub code: SignInCode,
    /// The current instant.
    pub now: Timestamp,
}

/// Where to send a code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeEmail {
    /// The member.
    pub to: EmailAddress,
    /// The language of the business.
    pub locale: Option<Locale>,
}

/// Somebody writes a code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignIn {
    /// The hash of the challenge they have.
    pub challenge: SecretHash,
    /// The code.
    pub code: SignInCode,
    /// The hash of a fresh session token.
    pub session: SecretHash,
    /// The hash of a fresh device token.
    pub device: SecretHash,
    /// The session the browser had, which ends.
    pub old_session: Option<SecretHash>,
    /// The device token the browser had, which is replaced.
    pub old_device: Option<SecretHash>,
    /// The current instant.
    pub now: Timestamp,
}

/// A session that works.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveSession {
    /// Whose it is.
    pub email: MemberEmail,
    /// When they signed in ([`is_recent_sign_in`](crate::is_recent_sign_in)).
    pub created: Timestamp,
}

/// The session that a code opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenedSession {
    /// Whose it is.
    pub email: MemberEmail,
    /// Their businesses, as [`MemberStore::memberships`] returns them.
    pub memberships: Vec<Membership>,
}

/// Codes and sessions.
pub trait SignInStore: Send + Sync {
    /// Stores the request, closes the open one of the same
    /// [`CodeSlot`](crate::CodeSlot) and, for a member, stores the
    /// [job](crate::sign_in_job) that emails the code, in one transaction.
    /// The slot is that of the device when it signed in with this email
    /// before, otherwise that of the email. Requests of one slot take turns,
    /// so [`code_wait`](crate::code_wait) holds under any concurrency.
    ///
    /// Also removes some requests, sessions and devices that ended.
    ///
    /// # Errors
    /// A backend failure.
    fn request_code(
        &self,
        request: CodeRequest,
    ) -> impl Future<Output = Result<CodeOutcome, StorageError>> + Send;

    /// Stores the hash of a code. `None`, and nothing stored, when the request
    /// is not open any more or its email is no longer a member of the business.
    ///
    /// # Errors
    /// A backend failure.
    fn issue_code(
        &self,
        code: CodeToIssue,
    ) -> impl Future<Output = Result<Option<CodeEmail>, StorageError>> + Send;

    /// Judges a code with [`PendingCode::check`](crate::PendingCode::check),
    /// and counts it or closes the request and stores the session. Attempts on
    /// one request take turns. `None` when no session was opened: not without a
    /// membership either. What is returned was read in the same transaction, so
    /// nothing else has to succeed once the code is spent.
    ///
    /// # Errors
    /// A backend failure.
    fn sign_in(
        &self,
        request: SignIn,
    ) -> impl Future<Output = Result<Option<OpenedSession>, StorageError>> + Send;

    /// A session, if it is live. Stores its use now and then; failing to do
    /// so is logged and does not fail the call.
    ///
    /// # Errors
    /// A backend failure.
    fn find_session(
        &self,
        session: SecretHash,
        now: Timestamp,
    ) -> impl Future<Output = Result<Option<LiveSession>, StorageError>> + Send;

    /// Ends one session, if it exists.
    ///
    /// # Errors
    /// A backend failure.
    fn sign_out(
        &self,
        session: SecretHash,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    /// Ends every session of the email, forgets its devices and closes its open
    /// requests, so a code already sent opens nothing. A sign-in that is under
    /// way at the same time does not survive it either.
    ///
    /// # Errors
    /// A backend failure.
    fn sign_out_everywhere(
        &self,
        email: MemberEmail,
        now: Timestamp,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
}

/// The members of the businesses.
pub trait MemberStore: Send + Sync {
    /// Adds a member on behalf of the operator: there is no actor to check, and
    /// no limit. Never changes one that exists. Takes turns with every other
    /// change to the configuration and bumps its version, if there are
    /// settings.
    ///
    /// # Errors
    /// [`StorageError::NotFound`] for an unknown business or professional,
    /// [`StorageError::OwnerExists`], [`StorageError::AlreadyMember`],
    /// [`TeamError::StaffTaken`](crate::TeamError::StaffTaken) or a backend
    /// failure.
    fn add_member(
        &self,
        member: NewMember,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    /// The businesses the email is a member of right now, by name. Leaves out
    /// those without settings: they have no name and no address yet.
    ///
    /// # Errors
    /// [`StorageError::Corrupt`] or a backend failure.
    fn memberships(
        &self,
        email: MemberEmail,
    ) -> impl Future<Output = Result<Vec<Membership>, StorageError>> + Send;

    /// Every member of a business, with the version a change to them is based
    /// on. `None` without settings.
    ///
    /// # Errors
    /// [`StorageError::Corrupt`] or a backend failure.
    fn load_team(
        &self,
        tenant: TenantId,
    ) -> impl Future<Output = Result<Option<Team>, StorageError>> + Send;

    /// Makes one change for the member `actor`, if [`Team::check`] accepts it on
    /// what is stored once the change has its turn: what `actor` was when they
    /// asked for it does not count. Bumps the version of the configuration, but
    /// that of no professional, because bookings do not depend on the members.
    ///
    /// # Errors
    /// [`StorageError::NotFound`] without settings, any [`TeamError`](crate::TeamError)
    /// as a [`StorageError`], or a backend failure. Nothing is written then.
    fn change_team(
        &self,
        tenant: TenantId,
        actor: UserId,
        based_on: u64,
        change: TeamChange,
    ) -> impl Future<Output = Result<ConfigurationSaved, StorageError>> + Send;
}
