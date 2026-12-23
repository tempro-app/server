//! Signing in to the panel, sessions and members.

use jiff::{SignedDuration, Timestamp};
use tempro_core::{
    CODE_LIMITS, CodeEmail, CodeHash, CodeOutcome, CodeRequest, CodeSlot, CodeToIssue, CodeVerdict,
    DEVICE_TTL, DisplayName, JobError, Locale, MAX_DEVICES, MemberEmail, Membership, NewMember,
    OpenedSession, PendingCode, Role, SESSION_IDLE, SecretHash, SessionTimes, SignIn, Slug,
    StaffId, StorageError, TenantId, UserId, code_wait, sign_in_job,
};

use super::jobs::insert_jobs;
use super::{Engine, Step, conclude, corrupt, instant};
use crate::business_session::BusinessSession as _;
use crate::email_session::EmailSession as _;
use crate::panel_session::{CodeKey, CodeRow, Ended, MemberRow, PanelSession as _};
use crate::session::{Backend, Session as _};

/// As long as the longest limit has to remember a request.
fn requests_kept() -> SignedDuration {
    let periods = CODE_LIMITS.iter().map(|(_, period)| *period);
    periods.max().unwrap_or_default()
}

fn before(now: Timestamp, age: SignedDuration) -> i64 {
    now.as_second().saturating_sub(age.as_secs())
}

fn digest(bytes: &[u8]) -> Result<[u8; 32], StorageError> {
    bytes.try_into().map_err(|_| corrupt("hash of wrong size"))
}

fn pending_of(row: &CodeRow) -> Result<PendingCode, StorageError> {
    let code = row.code.as_deref().map(digest).transpose()?;
    Ok(PendingCode {
        code: code.map(CodeHash::new),
        wrong: u32::try_from(row.wrong).map_err(|_| corrupt("number of codes out of range"))?,
        asked: instant(row.asked)?,
        closed: row.closed,
    })
}

fn email_of(raw: &str) -> Result<MemberEmail, StorageError> {
    MemberEmail::new(raw).map_err(|e| corrupt(e.to_string()))
}

impl<B: Backend> Engine<B> {
    pub(crate) async fn request_code(
        &self,
        request: &CodeRequest,
    ) -> Result<CodeOutcome, StorageError> {
        let mut session = self.backend.begin_panel(true).await?;
        let result = Self::request_and_clean(&mut session, request).await;
        conclude(session, result.map(Step::Commit)).await
    }

    async fn request_and_clean(
        session: &mut B::Session,
        request: &CodeRequest,
    ) -> Result<CodeOutcome, StorageError> {
        let now = request.now;
        let ended = Ended {
            codes: before(now, requests_kept()),
            sessions: before(now, SESSION_IDLE),
            devices: before(now, DEVICE_TTL),
        };
        session.limit_lock_wait().await?;
        let outcome = Self::request_code_in(session, request, ended).await?;
        // Last: it locks rows of anybody, and nothing after it waits for a
        // lock that somebody waiting for those rows could hold.
        session.clean(ended).await?;
        Ok(outcome)
    }

    async fn request_code_in(
        session: &mut B::Session,
        request: &CodeRequest,
        ended: Ended,
    ) -> Result<CodeOutcome, StorageError> {
        let (now, email) = (request.now, request.email.as_str());
        let mut slot = CodeSlot::of_email(&request.email);
        // Always this one first, also for a browser with a slot of its own:
        // signing out everywhere takes it, and so waits for this request.
        session.lock_slot(slot.as_bytes()).await?;
        if let Some(device) = &request.device
            && session
                .knows_device(device.as_bytes(), email, ended.devices)
                .await?
        {
            slot = CodeSlot::of_device(device);
            session.lock_slot(slot.as_bytes()).await?;
        }
        let slot = slot.as_bytes();
        let asked = session.asked_since(slot, ended.codes).await?;
        let asked: Vec<_> = asked.into_iter().map(instant).collect::<Result<_, _>>()?;
        if let Some(wait) = code_wait(&asked, now) {
            return Ok(CodeOutcome::TooMany { wait });
        }
        session.close_slot(slot, now.as_second()).await?;
        let row = CodeRow {
            id: request.id.as_uuid(),
            email: email.to_owned(),
            challenge: request.challenge.as_bytes().to_vec(),
            code: None,
            wrong: 0,
            asked: now.as_second(),
            closed: false,
        };
        session.insert_code(&row, slot).await?;

        if Self::enter_one_of(session, email).await? {
            let job = sign_in_job(request.job, request.id, now);
            let job = job.map_err(|e: JobError| StorageError::InvalidRequest(e.to_string()))?;
            insert_jobs(session, &[job]).await?;
        }
        Ok(CodeOutcome::Accepted)
    }

    /// Enters the business that sends the code, if the email is a member of
    /// any. The code opens them all; one with settings is preferred, because
    /// the email is in its language.
    async fn enter_one_of(session: &mut B::Session, email: &str) -> Result<bool, StorageError> {
        session.look_for(email).await?;
        let members = session.members_of(email).await?;
        for member in &members {
            session.enter(member.tenant).await?;
            if session.find_settings().await?.is_some() {
                return Ok(true);
            }
        }
        // In the last one, if any.
        Ok(!members.is_empty())
    }

    pub(crate) async fn issue_code(
        &self,
        issue: &CodeToIssue,
    ) -> Result<Option<CodeEmail>, StorageError> {
        let mut session = self.backend.begin_panel(true).await?;
        let result = Self::issue_code_in(&mut session, issue).await;
        conclude(session, result).await
    }

    async fn issue_code_in(
        session: &mut B::Session,
        issue: &CodeToIssue,
    ) -> Result<Step<Option<CodeEmail>>, StorageError> {
        session.limit_lock_wait().await?;
        let key = CodeKey::Id(issue.request.as_uuid());
        let Some(row) = session.lock_code(key).await? else {
            return Ok(Step::Discard(None));
        };
        session.enter(issue.tenant.as_uuid()).await?;
        if !pending_of(&row)?.is_open(issue.now) || !session.is_member(&row.email).await? {
            return Ok(Step::Discard(None));
        }
        let challenge = SecretHash::new(digest(&row.challenge)?);
        let hash = issue.code.hash(&challenge);
        session.set_code(row.id, hash.as_bytes()).await?;
        let settings = session.find_settings().await?;
        let locale = settings.map(|settings| Locale::new(&settings.locale));
        Ok(Step::Commit(Some(CodeEmail {
            to: email_of(&row.email)?.address().clone(),
            locale: locale.transpose().map_err(|e| corrupt(e.to_string()))?,
        })))
    }

    pub(crate) async fn sign_in(
        &self,
        request: &SignIn,
    ) -> Result<Option<OpenedSession>, StorageError> {
        let mut session = self.backend.begin_panel(true).await?;
        let result = Self::sign_in_in(&mut session, request).await;
        conclude(session, result).await
    }

    async fn sign_in_in(
        session: &mut B::Session,
        request: &SignIn,
    ) -> Result<Step<Option<OpenedSession>>, StorageError> {
        let now = request.now.as_second();
        let given = request.code.hash(&request.challenge);
        let key = CodeKey::Challenge(request.challenge.as_bytes());
        let Some(row) = session.lock_code(key).await? else {
            return Ok(Step::Discard(None));
        };
        match pending_of(&row)?.check(&given, request.now) {
            CodeVerdict::Closed => return Ok(Step::Discard(None)),
            CodeVerdict::Wrong => {
                session.count_wrong(row.id).await?;
                return Ok(Step::Commit(None));
            }
            CodeVerdict::Right => session.close_code(row.id, now).await?,
        }
        session.look_for(&row.email).await?;
        let members = session.members_of(&row.email).await?;
        if members.is_empty() {
            return Ok(Step::Commit(None));
        }
        if let Some(old) = &request.old_session {
            session.delete_session(old.as_bytes()).await?;
        }
        if let Some(old) = &request.old_device {
            session.delete_device(old.as_bytes()).await?;
        }
        let (token, device) = (request.session.as_bytes(), request.device.as_bytes());
        session.insert_session(token, &row.email, now).await?;
        session.insert_device(device, &row.email, now).await?;
        session
            .limit_devices(&row.email, device, MAX_DEVICES - 1)
            .await?;
        Ok(Step::Commit(Some(OpenedSession {
            email: email_of(&row.email)?,
            memberships: Self::named(session, members).await?,
        })))
    }

    pub(crate) async fn find_session(
        &self,
        token: SecretHash,
        now: Timestamp,
    ) -> Result<Option<MemberEmail>, StorageError> {
        let mut session = self.backend.begin_panel(false).await?;
        let row = session.session(token.as_bytes()).await;
        let _ = session.rollback().await;
        let Some(row) = row? else {
            return Ok(None);
        };
        let times = SessionTimes {
            created: instant(row.created)?,
            used: instant(row.used)?,
        };
        if !times.is_live(now) {
            return Ok(None);
        }
        if times.is_stale(now) {
            // The session is valid all the same; the next request tries again.
            if let Err(error) = self.touch(&token, now).await {
                tracing::warn!(%error, "the last use of a panel session was not stored");
            }
        }
        email_of(&row.email).map(Some)
    }

    async fn touch(&self, token: &SecretHash, now: Timestamp) -> Result<(), StorageError> {
        let mut session = self.backend.begin_panel(true).await?;
        let touched = session.touch_session(token.as_bytes(), now.as_second());
        let touched = touched.await.map(Step::Commit);
        conclude(session, touched).await
    }

    pub(crate) async fn sign_out(&self, token: SecretHash) -> Result<(), StorageError> {
        let mut session = self.backend.begin_panel(true).await?;
        let result = session.delete_session(token.as_bytes()).await;
        conclude(session, result.map(Step::Commit)).await
    }

    pub(crate) async fn sign_out_everywhere(
        &self,
        email: &MemberEmail,
        now: Timestamp,
    ) -> Result<(), StorageError> {
        let mut session = self.backend.begin_panel(true).await?;
        let result = Self::sign_out_everywhere_in(&mut session, email, now).await;
        conclude(session, result.map(Step::Commit)).await
    }

    /// Codes, sessions, devices: the order of `sign_in`. One that already has
    /// its code is waited for, and the session it stored is removed too.
    async fn sign_out_everywhere_in(
        session: &mut B::Session,
        email: &MemberEmail,
        now: Timestamp,
    ) -> Result<(), StorageError> {
        session.limit_lock_wait().await?;
        // Two at once would lock the rows of the email in any order.
        let slot = CodeSlot::of_email(email);
        session.lock_slot(slot.as_bytes()).await?;
        session.close_codes(email.as_str(), now.as_second()).await?;
        session.forget(email.as_str()).await
    }

    pub(crate) async fn add_member(&self, member: &NewMember) -> Result<(), StorageError> {
        let mut session = self.backend.begin(member.tenant.as_uuid(), true).await?;
        let result = Self::add_member_in(&mut session, member).await;
        conclude(session, result).await
    }

    async fn add_member_in(
        session: &mut B::Session,
        member: &NewMember,
    ) -> Result<Step<()>, StorageError> {
        let row = MemberRow {
            tenant: member.tenant.as_uuid(),
            id: member.member.as_uuid(),
            email: member.email.as_str().to_owned(),
            role: member.role.as_str().to_owned(),
            staff: member.staff.map(|staff| staff.as_uuid()),
        };
        if session.insert_member(&row).await? {
            return Ok(Step::Commit(()));
        }
        // One of the two unique constraints refused it.
        Err(if session.is_member(&row.email).await? {
            StorageError::AlreadyMember
        } else {
            StorageError::OwnerExists
        })
    }

    pub(crate) async fn memberships(
        &self,
        email: &MemberEmail,
    ) -> Result<Vec<Membership>, StorageError> {
        let mut session = self.backend.begin_panel(false).await?;
        let found = Self::memberships_in(&mut session, email.as_str()).await;
        let _ = session.rollback().await;
        found
    }

    async fn memberships_in(
        session: &mut B::Session,
        email: &str,
    ) -> Result<Vec<Membership>, StorageError> {
        session.look_for(email).await?;
        let members = session.members_of(email).await?;
        Self::named(session, members).await
    }

    /// The memberships with the name and the address of each business, by name.
    async fn named(
        session: &mut B::Session,
        members: Vec<MemberRow>,
    ) -> Result<Vec<Membership>, StorageError> {
        let mut found = Vec::new();
        for row in members {
            session.enter(row.tenant).await?;
            // Without a configuration there is no name and no address yet.
            let Some(settings) = session.find_settings().await? else {
                continue;
            };
            found.push(Membership {
                tenant: TenantId::new(row.tenant),
                member: UserId::new(row.id),
                role: Role::parse(&row.role).map_err(|e| corrupt(e.to_string()))?,
                staff: row.staff.map(StaffId::new),
                slug: Slug::new(&settings.slug).map_err(|e| corrupt(e.to_string()))?,
                business: DisplayName::new(&settings.name).map_err(|e| corrupt(e.to_string()))?,
            });
        }
        found.sort_by(|a, b| {
            let key = |m: &Membership| (m.business.as_str().to_lowercase(), m.tenant);
            key(a).cmp(&key(b))
        });
        Ok(found)
    }
}

/// Implements the ports of the panel for a store type with an `engine` field.
macro_rules! impl_panel_ports {
    ($store:ty) => {
        impl tempro_core::SignInStore for $store {
            async fn request_code(
                &self,
                request: tempro_core::CodeRequest,
            ) -> Result<tempro_core::CodeOutcome, tempro_core::StorageError> {
                self.engine.request_code(&request).await
            }

            async fn issue_code(
                &self,
                code: tempro_core::CodeToIssue,
            ) -> Result<Option<tempro_core::CodeEmail>, tempro_core::StorageError> {
                self.engine.issue_code(&code).await
            }

            async fn sign_in(
                &self,
                request: tempro_core::SignIn,
            ) -> Result<Option<tempro_core::OpenedSession>, tempro_core::StorageError> {
                self.engine.sign_in(&request).await
            }

            async fn find_session(
                &self,
                session: tempro_core::SecretHash,
                now: jiff::Timestamp,
            ) -> Result<Option<tempro_core::MemberEmail>, tempro_core::StorageError> {
                self.engine.find_session(session, now).await
            }

            async fn sign_out(
                &self,
                session: tempro_core::SecretHash,
            ) -> Result<(), tempro_core::StorageError> {
                self.engine.sign_out(session).await
            }

            async fn sign_out_everywhere(
                &self,
                email: tempro_core::MemberEmail,
                now: jiff::Timestamp,
            ) -> Result<(), tempro_core::StorageError> {
                self.engine.sign_out_everywhere(&email, now).await
            }
        }

        impl tempro_core::MemberStore for $store {
            async fn add_member(
                &self,
                member: tempro_core::NewMember,
            ) -> Result<(), tempro_core::StorageError> {
                self.engine.add_member(&member).await
            }

            async fn memberships(
                &self,
                email: tempro_core::MemberEmail,
            ) -> Result<Vec<tempro_core::Membership>, tempro_core::StorageError> {
                self.engine.memberships(&email).await
            }
        }
    };
}

pub(crate) use impl_panel_ports;
