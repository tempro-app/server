//! Who a business belongs to, and how that changes.
//!
//! There is always one owner. The owner offers the ownership to another
//! member, who becomes the owner by accepting: until then nothing changes. To
//! give it to somebody new, the owner first adds them as a member. Whoever runs
//! the server can also hand it over at once, for an owner who lost access.
//!
//! Offering and accepting take a [recent sign-in](crate::is_recent_sign_in),
//! so whoever steals a session that has been open for days cannot take the
//! business with it.

#[cfg(test)]
mod tests;

use std::num::NonZeroU32;

use jiff::{SignedDuration, Timestamp};

use crate::configuration::{Collection, LimitError};
use crate::ids::{JobId, TransferId, UserId};
use crate::job::{JobError, JobKind, JobPayload, NewJob};
use crate::member::{MemberEmail, Permission, Role};
use crate::sign_in::is_recent_sign_in;
use crate::team::{Team, TeamMember};

/// How long an offer can be accepted.
pub const TRANSFER_TTL: SignedDuration = SignedDuration::from_hours(7 * 24);

/// How long the addresses of a finished transfer are kept for its notices, at
/// least: longer than a running worker tries them.
pub const TRANSFER_KEPT: SignedDuration = SignedDuration::from_hours(7 * 24);

/// How long they are kept at most, when a notice is still unfinished.
pub const TRANSFER_KEPT_MAX: SignedDuration = SignedDuration::from_hours(30 * 24);

/// How long to wait for an unfinished notice before looking again.
const FORGET_AGAIN: SignedDuration = SignedDuration::from_hours(24);

/// The name of the transfer in the payload of its jobs.
pub const TRANSFER_FIELD: &str = "transfer_id";

/// The job that forgets a finished transfer.
pub const FORGET_TRANSFER: JobKind = JobKind::from_static("panel.ownership_forget");

/// As many as the emails about bookings.
const MAX_ATTEMPTS: NonZeroU32 = NonZeroU32::MIN.saturating_add(11);

/// What the owner does when somebody else becomes the owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviousOwner {
    /// Stays as an admin.
    Admin,
    /// Stops being a member.
    Leaves,
}

impl PreviousOwner {
    /// The stable name, stored and sent to the panel.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Leaves => "leaves",
        }
    }

    /// Reads [`PreviousOwner::as_str`]. `None` for anything else.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        let all = [Self::Admin, Self::Leaves];
        all.into_iter().find(|kind| kind.as_str() == name)
    }
}

/// An offer, as it is stored. It may not be open any more ([`Ownership`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OwnershipOffer {
    /// The transfer.
    pub id: TransferId,
    /// Who offers it.
    pub owner: UserId,
    /// Who may accept it.
    pub recipient: UserId,
    /// What the owner does then.
    pub previous_owner: PreviousOwner,
    /// When it was made.
    pub requested: Timestamp,
    /// From when on it cannot be accepted.
    pub expires: Timestamp,
}

impl OwnershipOffer {
    /// An offer made at `now`, in whole seconds, as they are stored.
    #[must_use]
    pub fn new(
        id: TransferId,
        owner: UserId,
        recipient: UserId,
        previous_owner: PreviousOwner,
        now: Timestamp,
    ) -> Self {
        let requested = Timestamp::from_second(now.as_second()).unwrap_or(now);
        Self {
            id,
            owner,
            recipient,
            previous_owner,
            requested,
            expires: later(requested, TRANSFER_TTL),
        }
    }
}

fn later(from: Timestamp, wait: SignedDuration) -> Timestamp {
    from.checked_add(wait).unwrap_or(Timestamp::MAX)
}

/// An offer that can be accepted, as its two parties see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenTransfer {
    /// The offer.
    pub offer: OwnershipOffer,
    /// The email of the recipient.
    pub recipient: MemberEmail,
}

/// Why the ownership is not offered, closed or handed over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum OwnershipError {
    /// Whoever asks is no member, perhaps since a moment ago.
    #[error("whoever asks is not a member of the business")]
    NotAMember,
    /// It is for the owner to offer, and for the recipient to accept.
    #[error("the role does not allow it")]
    Forbidden,
    /// Whoever asks has to sign in again.
    #[error("the session is not recent enough")]
    SignInNotRecent,
    /// The member to offer it to does not exist.
    #[error("unknown member")]
    UnknownMember,
    /// It would go to who has it.
    #[error("the member is the owner already")]
    AlreadyOwner,
    /// There is an open offer.
    #[error("the ownership is already offered")]
    AlreadyOffered,
    /// There is no such open offer, or it is about others.
    #[error("unknown transfer")]
    UnknownTransfer,
    /// There is nobody to take it from.
    #[error("the business has no owner")]
    NoOwner,
    /// There is no room for somebody new.
    #[error(transparent)]
    Limit(#[from] LimitError),
}

/// The two that a transfer is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferParties {
    /// Who has the ownership, or had it before the transfer.
    pub owner: MemberEmail,
    /// Who may accept it, or has it since.
    pub recipient: MemberEmail,
    /// What the owner does.
    pub previous_owner: PreviousOwner,
}

impl TransferParties {
    /// Who gets the email.
    #[must_use]
    pub const fn addressee(&self, email: OwnershipEmail) -> &MemberEmail {
        match email {
            OwnershipEmail::Invitation | OwnershipEmail::NewOwner => &self.recipient,
            OwnershipEmail::OfferNotice | OwnershipEmail::PreviousOwner => &self.owner,
        }
    }
}

/// The change from one owner to the next one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Handover {
    /// The owner until now, as they were.
    pub previous: TeamMember,
    /// What they do.
    pub previous_owner: PreviousOwner,
    /// The new owner, as they will be. They stay the same professional.
    pub next: TeamMember,
    /// Whether the new owner was not a member.
    pub joins: bool,
}

impl Handover {
    /// The previous owner as an admin, still the same professional, or `None`
    /// when they leave.
    #[must_use]
    pub fn previous_stays_as(&self) -> Option<TeamMember> {
        match self.previous_owner {
            PreviousOwner::Admin => Some(TeamMember {
                role: Role::Admin,
                ..self.previous.clone()
            }),
            PreviousOwner::Leaves => None,
        }
    }

    /// Whom to tell.
    #[must_use]
    pub fn parties(&self) -> TransferParties {
        TransferParties {
            owner: self.previous.email.clone(),
            recipient: self.next.email.clone(),
            previous_owner: self.previous_owner,
        }
    }
}

/// The members of a business and the offer it has, if any, at one instant.
///
/// The whole decision about a transfer, so it has to be made on what is stored
/// when the change is written.
#[derive(Debug, Clone, Copy)]
pub struct Ownership<'a> {
    team: &'a Team,
    offer: Option<OwnershipOffer>,
    now: Timestamp,
}

impl<'a> Ownership<'a> {
    /// `stored` counts as none once it expired, when whoever made it is not
    /// the owner any more or when the recipient is no longer a member.
    #[must_use]
    pub fn new(team: &'a Team, stored: Option<OwnershipOffer>, now: Timestamp) -> Self {
        let offer = stored.filter(|offer| {
            let owner = team.owner().map(|owner| owner.id);
            now < offer.expires
                && owner == Some(offer.owner)
                && team.find(offer.recipient).is_some()
        });
        Self { team, offer, now }
    }

    /// The offer that can be accepted now.
    #[must_use]
    pub fn open(&self) -> Option<OpenTransfer> {
        let offer = self.offer?;
        let recipient = self.team.find(offer.recipient)?.email.clone();
        Some(OpenTransfer { offer, recipient })
    }

    /// The open offer, if `member` is one of the two it is about.
    #[must_use]
    pub fn seen_by(&self, member: UserId) -> Option<OpenTransfer> {
        self.open()
            .filter(|open| [open.offer.owner, open.offer.recipient].contains(&member))
    }

    /// Whom the open offer `id` is about.
    #[must_use]
    pub fn parties(&self, id: TransferId) -> Option<TransferParties> {
        let open = self.open().filter(|open| open.offer.id == id)?;
        Some(TransferParties {
            owner: self.team.owner()?.email.clone(),
            recipient: open.recipient,
            previous_owner: open.offer.previous_owner,
        })
    }

    /// Whether `actor`, who signed in at `signed_in`, may offer the ownership
    /// to `recipient`.
    ///
    /// # Errors
    /// [`OwnershipError`]. Only the owner learns anything beyond their role.
    pub fn check_offer(
        &self,
        actor: UserId,
        signed_in: Timestamp,
        recipient: UserId,
    ) -> Result<(), OwnershipError> {
        let role = self.member(actor)?.role;
        let may = role.allows(Permission::OfferOwnership);
        ensure(may, OwnershipError::Forbidden)?;
        self.check_recent(signed_in)?;
        ensure(recipient != actor, OwnershipError::AlreadyOwner)?;
        let known = self.team.find(recipient).is_some();
        ensure(known, OwnershipError::UnknownMember)?;
        ensure(self.offer.is_none(), OwnershipError::AlreadyOffered)
    }

    /// Whether `actor` may close the offer `id`: the owner cancels it and the
    /// recipient declines it.
    ///
    /// # Errors
    /// [`OwnershipError::NotAMember`] or [`OwnershipError::UnknownTransfer`],
    /// also for the offer of others.
    pub fn check_close(&self, actor: UserId, id: TransferId) -> Result<(), OwnershipError> {
        self.offer_for(actor, id).map(drop)
    }

    /// What changes when `actor`, who signed in at `signed_in`, accepts the
    /// offer `id`.
    ///
    /// # Errors
    /// [`OwnershipError`]. Only the two it is about learn that there is an
    /// offer.
    pub fn accept(
        &self,
        actor: UserId,
        signed_in: Timestamp,
        id: TransferId,
    ) -> Result<Handover, OwnershipError> {
        let offer = self.offer_for(actor, id)?;
        ensure(actor == offer.recipient, OwnershipError::Forbidden)?;
        self.check_recent(signed_in)?;
        let next = self.member(actor)?.clone();
        self.handover(next, false, offer.previous_owner)
    }

    /// What changes when whoever runs the server hands the business over to
    /// `email`, whatever is on offer. Somebody new gets the identifier `fresh`.
    ///
    /// # Errors
    /// [`OwnershipError::NoOwner`], [`OwnershipError::AlreadyOwner`] or, for
    /// somebody new, [`OwnershipError::Limit`]: a previous owner who leaves
    /// makes room.
    pub fn hand_over(
        &self,
        fresh: UserId,
        email: &MemberEmail,
        previous_owner: PreviousOwner,
    ) -> Result<Handover, OwnershipError> {
        let owner = self.team.owner().ok_or(OwnershipError::NoOwner)?;
        ensure(owner.email != *email, OwnershipError::AlreadyOwner)?;
        let members = self.team.members();
        if let Some(known) = members.iter().find(|member| member.email == *email) {
            return self.handover(known.clone(), false, previous_owner);
        }
        let leaving = usize::from(previous_owner == PreviousOwner::Leaves);
        Collection::Members.check_another(members.len() - leaving)?;
        let new = TeamMember {
            id: fresh,
            email: email.clone(),
            role: Role::Owner,
            staff: None,
        };
        self.handover(new, true, previous_owner)
    }

    fn handover(
        &self,
        next: TeamMember,
        joins: bool,
        previous_owner: PreviousOwner,
    ) -> Result<Handover, OwnershipError> {
        let previous = self.team.owner().ok_or(OwnershipError::NoOwner)?;
        Ok(Handover {
            previous: previous.clone(),
            previous_owner,
            next: TeamMember {
                role: Role::Owner,
                ..next
            },
            joins,
        })
    }

    fn member(&self, id: UserId) -> Result<&TeamMember, OwnershipError> {
        self.team.find(id).ok_or(OwnershipError::NotAMember)
    }

    /// The open offer `id`, if `actor` is one of the two it is about.
    fn offer_for(&self, actor: UserId, id: TransferId) -> Result<OwnershipOffer, OwnershipError> {
        self.member(actor)?;
        let seen = self.seen_by(actor).map(|open| open.offer);
        seen.filter(|offer| offer.id == id)
            .ok_or(OwnershipError::UnknownTransfer)
    }

    fn check_recent(&self, signed_in: Timestamp) -> Result<(), OwnershipError> {
        let recent = is_recent_sign_in(signed_in, self.now);
        ensure(recent, OwnershipError::SignInNotRecent)
    }
}

fn ensure(holds: bool, error: OwnershipError) -> Result<(), OwnershipError> {
    if holds { Ok(()) } else { Err(error) }
}

/// An email about a transfer. Each one goes to one person, so a failure with
/// one does not repeat the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnershipEmail {
    /// Asks the recipient to accept.
    Invitation,
    /// Tells the owner that their business is on offer, in case it was not
    /// them.
    OfferNotice,
    /// Tells the new owner that it is done.
    NewOwner,
    /// Tells the previous owner that it is done, also when they left.
    PreviousOwner,
}

impl OwnershipEmail {
    /// Every email.
    pub const ALL: [Self; 4] = [
        Self::Invitation,
        Self::OfferNotice,
        Self::NewOwner,
        Self::PreviousOwner,
    ];

    /// The kind of the job that sends it.
    #[must_use]
    pub const fn job_kind(self) -> JobKind {
        JobKind::from_static(match self {
            Self::Invitation => "panel.ownership_invitation",
            Self::OfferNotice => "panel.ownership_offer_notice",
            Self::NewOwner => "panel.ownership_new_owner",
            Self::PreviousOwner => "panel.ownership_previous_owner",
        })
    }

    /// Whether it only makes sense while the offer is open. The others are
    /// about a transfer that is done.
    #[must_use]
    pub const fn is_about_an_offer(self) -> bool {
        matches!(self, Self::Invitation | Self::OfferNotice)
    }
}

fn job(
    id: JobId,
    kind: JobKind,
    transfer: TransferId,
    run_at: Timestamp,
) -> Result<NewJob, JobError> {
    let payload = JobPayload::of_ids(&[(TRANSFER_FIELD, transfer.as_uuid())]);
    payload.map(|payload| NewJob {
        id,
        kind,
        payload,
        run_at,
        max_attempts: MAX_ATTEMPTS,
    })
}

/// The jobs to store with an offer. The payloads name the transfer only.
///
/// # Errors
/// None in practice: the payload has a valid field name.
pub fn offer_jobs(
    ids: [JobId; 2],
    transfer: TransferId,
    now: Timestamp,
) -> Result<Vec<NewJob>, JobError> {
    let emails = [OwnershipEmail::Invitation, OwnershipEmail::OfferNotice];
    let jobs = ids.into_iter().zip(emails);
    jobs.map(|(id, email)| job(id, email.job_kind(), transfer, now))
        .collect()
}

/// The jobs to store with a transfer that is done: its two notices, and the one
/// that forgets the addresses they need after [`TRANSFER_KEPT`].
///
/// # Errors
/// As [`offer_jobs`].
pub fn handover_jobs(
    ids: [JobId; 3],
    transfer: TransferId,
    now: Timestamp,
) -> Result<Vec<NewJob>, JobError> {
    let kinds = [
        (OwnershipEmail::NewOwner.job_kind(), now),
        (OwnershipEmail::PreviousOwner.job_kind(), now),
        (FORGET_TRANSFER, later(now, TRANSFER_KEPT)),
    ];
    let jobs = ids.into_iter().zip(kinds);
    jobs.map(|(id, (kind, run_at))| job(id, kind, transfer, run_at))
        .collect()
}

/// The job that forgets a transfer at `run_at`.
///
/// # Errors
/// As [`offer_jobs`].
pub fn forget_job(id: JobId, transfer: TransferId, run_at: Timestamp) -> Result<NewJob, JobError> {
    job(id, FORGET_TRANSFER, transfer, run_at)
}

/// When to look again at a transfer done at `completed`, or `None` to forget it
/// at `now`. It waits while a notice is `unfinished`, which still needs the
/// addresses, but not beyond [`TRANSFER_KEPT_MAX`].
#[must_use]
pub fn forget_later(completed: Timestamp, unfinished: bool, now: Timestamp) -> Option<Timestamp> {
    let last = later(completed, TRANSFER_KEPT_MAX);
    (unfinished && now < last).then(|| later(now, FORGET_AGAIN).min(last))
}
