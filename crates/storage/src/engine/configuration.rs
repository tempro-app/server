//! Changing the configuration of a business from its panel.
//!
//! One transaction: take the configuration lock, compare the version, write,
//! and bump the professionals the change affects, which waits for the bookings
//! being stored for them and makes those computed before it start again.

use jiff::Timestamp;
use jiff::civil::Date;
use tempro_core::{
    Collection, Configuration, ConfigurationChange, ConfigurationSaved, DayOff, DayOffId,
    DayOffReason, DayRange, Professional, Service, StaffId, StorageError, TenantId,
    check_day_off_dates,
};
use uuid::Uuid;

use super::business::{intervals_of, invalid, time_zone_of};
use super::{Engine, Step, conclude, version_of};
use crate::business_session::{BusinessSession as _, StaffRow};
use crate::configuration_session::{ConfigurationSession as _, DayOffRow};
use crate::email_session::EmailSession as _;
use crate::session::{Backend, Session as _};

/// The days of a row of `days_off`.
pub(super) fn days_of(row: &DayOffRow) -> Result<DayRange, StorageError> {
    let date = |text: &str| text.parse::<Date>().map_err(invalid("day off"));
    DayRange::new(date(&row.first)?, date(&row.last)?).map_err(invalid("day off"))
}

fn day_off_of(row: &DayOffRow, reasons: &[(Uuid, String)]) -> Result<DayOff, StorageError> {
    let reason = reasons.iter().find(|(id, _)| *id == row.id);
    let reason = reason.map(|(_, text)| DayOffReason::new(text));
    Ok(DayOff {
        id: DayOffId::new(row.id),
        staff: row.staff.map(StaffId::new),
        days: days_of(row)?,
        reason: reason.transpose().map_err(invalid("day off"))?,
    })
}

/// The professionals the panel shows: those that were configured.
fn is_shown(row: &StaffRow, staff: StaffId) -> bool {
    row.id == staff.as_uuid() && row.name.is_some()
}

fn already_there() -> StorageError {
    StorageError::InvalidRequest("what is added must be new".to_owned())
}

impl<B: Backend> Engine<B> {
    pub(crate) async fn load_configuration(
        &self,
        tenant: TenantId,
    ) -> Result<Option<Configuration>, StorageError> {
        let mut session = self.backend.begin_snapshot(tenant.as_uuid()).await?;
        let configuration = Self::configuration_in(&mut session, tenant).await;
        let _ = session.rollback().await;
        configuration
    }

    async fn configuration_in(
        session: &mut B::Session,
        tenant: TenantId,
    ) -> Result<Option<Configuration>, StorageError> {
        let Some(version) = session.config_version().await? else {
            return Ok(None);
        };
        let Some(business) = Self::business_in(session, tenant).await? else {
            return Ok(None);
        };
        let (days_off, reasons) = (session.days_off().await?, session.day_off_reasons().await?);
        let days_off = days_off.iter().map(|row| day_off_of(row, &reasons));
        Ok(Some(Configuration {
            version: version_of(version),
            business,
            days_off: days_off.collect::<Result<_, _>>()?,
        }))
    }

    pub(crate) async fn change_configuration(
        &self,
        tenant: TenantId,
        based_on: u64,
        change: ConfigurationChange,
    ) -> Result<ConfigurationSaved, StorageError> {
        change.check()?;
        let mut session = self.backend.begin(tenant.as_uuid(), true).await?;
        let result = Self::change_in(&mut session, based_on, &change).await;
        conclude(session, result.map(Step::Commit)).await
    }

    async fn change_in(
        session: &mut B::Session,
        based_on: u64,
        change: &ConfigurationChange,
    ) -> Result<ConfigurationSaved, StorageError> {
        // Whoever waits for a professional holds the configuration meanwhile.
        session.limit_lock_wait().await?;
        session.lock_config().await?;
        let current = session.config_version().await?;
        if version_of(current.ok_or(StorageError::NotFound)?) != based_on {
            return Err(StorageError::StaleVersion);
        }
        let mut affected_appointments = 0;
        match change {
            ConfigurationChange::AddService(service) => Self::add_service(session, service).await?,
            ConfigurationChange::ReplaceService(service) => {
                let services = session.services().await?;
                if !services.iter().any(|row| row.id == service.id.as_uuid()) {
                    return Err(StorageError::NotFound);
                }
                Self::write_service(session, service).await?;
            }
            ConfigurationChange::AddProfessional(professional) => {
                Self::add_professional(session, professional).await?;
            }
            ConfigurationChange::ReplaceProfessional(professional) => {
                Self::find_shown(session, professional.id).await?;
                Self::check_services(session, professional).await?;
                Self::write_professional(session, professional).await?;
            }
            ConfigurationChange::ReplaceHours(hours) => {
                session.replace_hours(&intervals_of(hours)).await?;
                Self::bump_everyone(session).await?;
            }
            ConfigurationChange::AddDayOff { day_off, now } => {
                affected_appointments = Self::add_day_off(session, day_off, *now).await?;
            }
            ConfigurationChange::RemoveDayOff(id) => {
                let staff = session.delete_day_off(id.as_uuid()).await?;
                let staff = staff.ok_or(StorageError::NotFound)?;
                Self::bump_absent(session, staff).await?;
            }
        }
        let version = session.bump_configuration().await?;
        Ok(ConfigurationSaved {
            version: version.map(version_of).ok_or(StorageError::NotFound)?,
            affected_appointments,
        })
    }

    async fn add_service(session: &mut B::Session, service: &Service) -> Result<(), StorageError> {
        let services = session.services().await?;
        if services.iter().any(|row| row.id == service.id.as_uuid()) {
            return Err(already_there());
        }
        Collection::Services.check_another(services.len())?;
        Self::write_service(session, service).await
    }

    async fn add_professional(
        session: &mut B::Session,
        professional: &Professional,
    ) -> Result<(), StorageError> {
        let staff = session.staff().await?;
        let id = professional.id.as_uuid();
        if staff.iter().any(|row| row.id == id) {
            return Err(already_there());
        }
        let shown = staff.iter().filter(|row| row.name.is_some()).count();
        Collection::Professionals.check_another(shown)?;
        Self::check_services(session, professional).await?;
        session.create_staff(id).await?;
        Self::write_professional(session, professional).await
    }

    async fn find_shown(session: &mut B::Session, staff: StaffId) -> Result<(), StorageError> {
        let rows = session.staff().await?;
        let found = rows.iter().any(|row| is_shown(row, staff));
        found.then_some(()).ok_or(StorageError::NotFound)
    }

    async fn check_services(
        session: &mut B::Session,
        professional: &Professional,
    ) -> Result<(), StorageError> {
        let services = session.services().await?;
        let known = |id: Uuid| services.iter().any(|row| row.id == id);
        let mut performed = professional.services.iter();
        let all = performed.all(|service| known(service.as_uuid()));
        all.then_some(()).ok_or(StorageError::UnknownService)
    }

    /// Stores the day off and returns how many appointments it affects.
    async fn add_day_off(
        session: &mut B::Session,
        day_off: &DayOff,
        now: Timestamp,
    ) -> Result<u64, StorageError> {
        let settings = session
            .find_settings()
            .await?
            .ok_or(StorageError::NotFound)?;
        let time_zone = time_zone_of(&settings)?;
        let today = time_zone.date_of(now);
        check_day_off_dates(&day_off.days, today)?;
        if let Some(staff) = day_off.staff {
            Self::find_shown(session, staff).await?;
        }
        let staff = day_off.staff.map(|id| id.as_uuid());
        // From here on every booking for them waits, and then starts again.
        let absent = Self::bump_absent(session, staff).await?;

        session.delete_days_off_before(&today.to_string()).await?;
        let stored = session.days_off().await?.len();
        Collection::DaysOff.check_another(stored)?;
        let row = DayOffRow {
            id: day_off.id.as_uuid(),
            staff,
            first: day_off.days.first().to_string(),
            last: day_off.days.last().to_string(),
        };
        let reason = day_off.reason.as_ref().map(DayOffReason::as_str);
        session.insert_day_off(&row, reason).await?;

        let bounds = day_off.days.bounds(time_zone.zone());
        let (start, end) = bounds.map_err(|e| StorageError::InvalidRequest(e.to_string()))?;
        // Those that have begun are not affected any more.
        let from = start.as_second().max(now.as_second().saturating_add(1));
        let mut affected = 0;
        for id in absent {
            affected += session
                .count_appointments(id, from, end.as_second())
                .await?;
        }
        u64::try_from(affected).map_err(invalid("number of appointments"))
    }

    /// Bumps one professional, or everybody. Returns who.
    async fn bump_absent(
        session: &mut B::Session,
        staff: Option<Uuid>,
    ) -> Result<Vec<Uuid>, StorageError> {
        match staff {
            Some(id) => Self::bump_all(session, [id]).await.map(|()| vec![id]),
            None => Self::bump_everyone(session).await,
        }
    }
}
