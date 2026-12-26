//! The members of a business: listing and changing them.
//!
//! A change takes the configuration lock first, and only then reads who there
//! is. So what it decides on, the role of whoever asks included, stays as it is
//! until it is written.

use tempro_core::{
    ConfigurationSaved, NewMember, StaffId, StorageError, Team, TeamChange, TeamError, TeamMember,
    TenantId, UserId,
};
use uuid::Uuid;

use super::panel::{email_of, role_of};
use super::{Engine, Step, conclude, version_of};
use crate::business_session::BusinessSession as _;
use crate::configuration_session::ConfigurationSession as _;
use crate::email_session::EmailSession as _;
use crate::panel_session::{MemberRow, PanelSession as _};
use crate::session::{Backend, Session as _};
use crate::team_session::TeamSession as _;

fn member_of(row: &MemberRow) -> Result<TeamMember, StorageError> {
    Ok(TeamMember {
        id: UserId::new(row.id),
        email: email_of(&row.email)?,
        role: role_of(&row.role)?,
        staff: row.staff.map(StaffId::new),
    })
}

pub(super) fn row_of(tenant: TenantId, member: &TeamMember) -> MemberRow {
    MemberRow {
        tenant: tenant.as_uuid(),
        id: member.id.as_uuid(),
        email: member.email.as_str().to_owned(),
        role: member.role.as_str().to_owned(),
        staff: member.staff.map(|staff| staff.as_uuid()),
    }
}

impl<B: Backend> Engine<B> {
    pub(crate) async fn load_team(&self, tenant: TenantId) -> Result<Option<Team>, StorageError> {
        let mut session = self.backend.begin_snapshot(tenant.as_uuid()).await?;
        let team = Self::team_in(&mut session).await;
        let _ = session.rollback().await;
        team
    }

    pub(super) async fn team_in(session: &mut B::Session) -> Result<Option<Team>, StorageError> {
        let Some(version) = session.config_version().await? else {
            return Ok(None);
        };
        let members = session.members().await?;
        let members = members.iter().map(member_of).collect::<Result<_, _>>()?;
        Ok(Some(Team::new(version_of(version), members)))
    }

    pub(crate) async fn change_team(
        &self,
        tenant: TenantId,
        actor: UserId,
        based_on: u64,
        change: &TeamChange,
    ) -> Result<ConfigurationSaved, StorageError> {
        let mut session = self.backend.begin(tenant.as_uuid(), true).await?;
        let result = Self::change_team_in(&mut session, tenant, actor, based_on, change).await;
        conclude(session, result.map(Step::Commit)).await
    }

    async fn change_team_in(
        session: &mut B::Session,
        tenant: TenantId,
        actor: UserId,
        based_on: u64,
        change: &TeamChange,
    ) -> Result<ConfigurationSaved, StorageError> {
        session.limit_lock_wait().await?;
        session.lock_config().await?;
        let team = Self::team_in(session).await?;
        let team = team.ok_or(StorageError::NotFound)?;
        // Those the panel shows, active or not.
        let staff = session.staff().await?.into_iter();
        let shown = staff.filter(|row| row.name.is_some());
        let shown: Vec<_> = shown.map(|row| StaffId::new(row.id)).collect();
        team.check(actor, based_on, change, &shown)?;

        match change {
            TeamChange::Add(member) => {
                if !session.insert_member(&row_of(tenant, member)).await? {
                    let new = "what is added must be new".to_owned();
                    return Err(StorageError::InvalidRequest(new));
                }
            }
            TeamChange::Replace {
                member,
                role,
                staff,
            } => {
                let staff = staff.map(|staff| staff.as_uuid());
                session
                    .update_member(member.as_uuid(), role.as_str(), staff)
                    .await?;
            }
            TeamChange::Remove(member) => session.delete_member(member.as_uuid()).await?,
        }
        let version = session.bump_configuration().await?;
        Ok(ConfigurationSaved {
            version: version.map(version_of).ok_or(StorageError::NotFound)?,
            affected_appointments: 0,
        })
    }

    pub(crate) async fn add_member(&self, member: &NewMember) -> Result<(), StorageError> {
        let mut session = self.backend.begin(member.tenant.as_uuid(), true).await?;
        let result = Self::add_member_in(&mut session, member).await;
        conclude(session, result.map(Step::Commit)).await
    }

    async fn add_member_in(
        session: &mut B::Session,
        member: &NewMember,
    ) -> Result<(), StorageError> {
        session.limit_lock_wait().await?;
        session.lock_config().await?;
        let row = MemberRow {
            tenant: member.tenant.as_uuid(),
            id: member.member.as_uuid(),
            email: member.email.as_str().to_owned(),
            role: member.role.as_str().to_owned(),
            staff: member.staff.map(|staff| staff.as_uuid()),
        };
        if !session.insert_member(&row).await? {
            // One of the two unique constraints refused it.
            return Err(if session.is_member(&row.email).await? {
                StorageError::AlreadyMember
            } else {
                StorageError::OwnerExists
            });
        }
        if let Some(staff) = row.staff {
            Self::check_only_link(session, staff).await?;
        }
        // Without settings there is no version yet.
        session.bump_configuration().await?;
        Ok(())
    }

    /// Fails when more than one member is the professional `staff`.
    async fn check_only_link(session: &mut B::Session, staff: Uuid) -> Result<(), StorageError> {
        let members = session.members().await?;
        let linked = members.iter().filter(|row| row.staff == Some(staff));
        if linked.count() > 1 {
            return Err(TeamError::StaffTaken.into());
        }
        Ok(())
    }
}
