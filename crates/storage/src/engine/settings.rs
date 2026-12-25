//! Changing the settings of a business from its panel.
//!
//! Like a change to the members, it takes the configuration lock first and only
//! then reads who asks. What bookings depend on is compared with what is
//! stored, so that a new name or other emails neither wait for the bookings
//! being stored nor make those under way start again.

use tempro_core::{ConfigurationSaved, SettingsChange, StorageError, TenantId, UserId};

use super::business::{settings_of, settings_row};
use super::{Engine, Step, conclude, version_of};
use crate::business_session::BusinessSession as _;
use crate::configuration_session::ConfigurationSession as _;
use crate::email_session::EmailSession as _;
use crate::session::Backend;

impl<B: Backend> Engine<B> {
    pub(crate) async fn change_settings(
        &self,
        tenant: TenantId,
        actor: UserId,
        based_on: u64,
        change: SettingsChange,
    ) -> Result<ConfigurationSaved, StorageError> {
        change.check()?;
        let mut session = self.backend.begin(tenant.as_uuid(), true).await?;
        let result = Self::change_settings_in(&mut session, actor, based_on, change).await;
        conclude(session, result.map(Step::Commit)).await
    }

    async fn change_settings_in(
        session: &mut B::Session,
        actor: UserId,
        based_on: u64,
        change: SettingsChange,
    ) -> Result<ConfigurationSaved, StorageError> {
        session.limit_lock_wait().await?;
        session.lock_config().await?;
        let team = Self::team_in(session).await?;
        let team = team.ok_or(StorageError::NotFound)?;
        team.check_manager(actor, based_on)?;

        let row = session.find_settings().await?;
        let row = row.ok_or(StorageError::NotFound)?;
        let stored = settings_of(&row, session.hours().await?)?;
        let affects_bookings = change.affects_bookings(&stored);
        let settings = change.apply_to(stored);
        session.upsert_settings(&settings_row(&settings)).await?;
        if affects_bookings {
            Self::bump_everyone(session).await?;
        }
        let version = session.bump_configuration().await?;
        Ok(ConfigurationSaved {
            version: version.map(version_of).ok_or(StorageError::NotFound)?,
            affected_appointments: 0,
        })
    }
}
