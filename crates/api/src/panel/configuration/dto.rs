//! The JSON of the configuration. Field names are part of the contract
//! (`api/openapi.yaml`); requests reject fields they do not know. No request
//! has a `Debug`: names and reasons stay out of the logs.

use jiff::civil::{Date, Time, Weekday};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use tempro_core::{
    Configuration, ConfigurationSaved, DailyInterval, DayOff, DayOffId, DayOffReason, DayRange,
    DisplayName, Professional, Service, ServiceId, ServiceTiming, StaffId, WeeklySchedule,
};
use uuid::Uuid;

use crate::error::ApiError;
use crate::panel::settings::SettingsDto;

/// Monday first, as schedules are listed.
const WEEK: [(&str, Weekday); 7] = [
    ("monday", Weekday::Monday),
    ("tuesday", Weekday::Tuesday),
    ("wednesday", Weekday::Wednesday),
    ("thursday", Weekday::Thursday),
    ("friday", Weekday::Friday),
    ("saturday", Weekday::Saturday),
    ("sunday", Weekday::Sunday),
];

/// Hours of one weekday, in requests and responses.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct IntervalDto {
    weekday: String,
    start: String,
    end: String,
}

/// `HH:MM`, and no other spelling.
fn time_of(text: &str) -> Result<Time, ApiError> {
    let time = Time::strptime("%H:%M", text).map_err(|_| ApiError::INVALID_REQUEST)?;
    if text_of(time) == text {
        Ok(time)
    } else {
        Err(ApiError::INVALID_REQUEST)
    }
}

fn text_of(time: Time) -> String {
    format!("{:02}:{:02}", time.hour(), time.minute())
}

/// `YYYY-MM-DD`, and no other spelling.
fn date_of(text: &str) -> Result<Date, ApiError> {
    let date: Date = text.parse().map_err(|_| ApiError::INVALID_REQUEST)?;
    if date.to_string() == text {
        Ok(date)
    } else {
        Err(ApiError::INVALID_REQUEST)
    }
}

fn schedule_of(intervals: &[IntervalDto]) -> Result<WeeklySchedule, ApiError> {
    let mut schedule = WeeklySchedule::new();
    for interval in intervals {
        let named = WEEK.iter().find(|(name, _)| *name == interval.weekday);
        let (_, weekday) = *named.ok_or(ApiError::INVALID_REQUEST)?;
        let (start, end) = (time_of(&interval.start)?, time_of(&interval.end)?);
        DailyInterval::new(start, end)
            .and_then(|interval| schedule.add_interval(weekday, interval))
            .map_err(|_| ApiError::INVALID_SCHEDULE)?;
    }
    Ok(schedule)
}

fn intervals_of(schedule: &WeeklySchedule) -> Vec<IntervalDto> {
    WEEK.iter()
        .flat_map(|&(name, weekday)| {
            let intervals = schedule.intervals_on(weekday).iter();
            intervals.map(move |interval| IntervalDto {
                weekday: name.to_owned(),
                start: text_of(interval.start()),
                end: text_of(interval.end()),
            })
        })
        .collect()
}

fn name_of(text: &str) -> Result<DisplayName, ApiError> {
    DisplayName::new(text).map_err(|_| ApiError::INVALID_DISPLAY_NAME)
}

// ---------------------------------------------------------------- requests

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ServiceBody {
    name: String,
    active: bool,
    duration_minutes: u32,
    buffer_minutes: u32,
    price: PriceBody,
}

/// Without a currency: that of the business is the only one.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PriceBody {
    amount_minor: u32,
}

impl ServiceBody {
    pub(super) fn into_service(self, id: ServiceId) -> Result<Service, ApiError> {
        let minutes = |minutes: u32| SignedDuration::from_mins(minutes.into());
        let timing =
            ServiceTiming::new(minutes(self.duration_minutes), minutes(self.buffer_minutes));
        Ok(Service {
            id,
            name: name_of(&self.name)?,
            timing: timing.map_err(|_| ApiError::INVALID_SERVICE)?,
            price_minor: self.price.amount_minor,
            active: self.active,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StaffBody {
    name: String,
    active: bool,
    service_ids: Vec<Uuid>,
    shifts: Vec<IntervalDto>,
}

impl StaffBody {
    pub(super) fn into_professional(self, id: StaffId) -> Result<Professional, ApiError> {
        Ok(Professional {
            id,
            name: name_of(&self.name)?,
            active: self.active,
            services: self.service_ids.into_iter().map(ServiceId::new).collect(),
            shifts: schedule_of(&self.shifts)?,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct HoursBody {
    opening_hours: Vec<IntervalDto>,
}

impl HoursBody {
    pub(super) fn into_schedule(self) -> Result<WeeklySchedule, ApiError> {
        schedule_of(&self.opening_hours)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DayOffBody {
    staff_id: Option<Uuid>,
    first_day: String,
    last_day: String,
    reason: Option<String>,
}

impl DayOffBody {
    pub(super) fn into_day_off(self, id: DayOffId) -> Result<DayOff, ApiError> {
        let reason = self.reason.as_deref().map(DayOffReason::new);
        Ok(DayOff {
            id,
            staff: self.staff_id.map(StaffId::new),
            days: DayRange::new(date_of(&self.first_day)?, date_of(&self.last_day)?)?,
            reason: reason.transpose()?,
        })
    }
}

// --------------------------------------------------------------- responses

#[derive(Serialize)]
struct PriceDto {
    amount_minor: u32,
    currency: String,
}

#[derive(Serialize)]
struct ServiceDto {
    id: Uuid,
    name: String,
    active: bool,
    duration_minutes: i64,
    buffer_minutes: i64,
    price: PriceDto,
}

#[derive(Serialize)]
struct StaffDto {
    id: Uuid,
    name: String,
    active: bool,
    service_ids: Vec<Uuid>,
    shifts: Vec<IntervalDto>,
}

#[derive(Serialize)]
struct DayOffDto {
    id: Uuid,
    staff_id: Option<Uuid>,
    first_day: String,
    last_day: String,
    reason: Option<String>,
}

#[derive(Serialize)]
pub(super) struct ConfigurationDto {
    version: u64,
    slug: String,
    time_zone: String,
    currency: String,
    settings: SettingsDto,
    /// Whether this server can send the emails the settings choose.
    emails_available: bool,
    opening_hours: Vec<IntervalDto>,
    services: Vec<ServiceDto>,
    staff: Vec<StaffDto>,
    days_off: Vec<DayOffDto>,
}

impl ConfigurationDto {
    pub(super) fn new(
        configuration: &Configuration,
        now: Timestamp,
        emails_available: bool,
    ) -> Self {
        let business = &configuration.business;
        let settings = &business.settings;
        let service = |service: &Service| ServiceDto {
            id: service.id.as_uuid(),
            name: service.name.as_str().to_owned(),
            active: service.active,
            duration_minutes: service.timing.duration().as_mins(),
            buffer_minutes: service.timing.buffer_after().as_mins(),
            price: PriceDto {
                amount_minor: service.price_minor,
                currency: settings.currency.as_str().to_owned(),
            },
        };
        let staff = |professional: &Professional| StaffDto {
            id: professional.id.as_uuid(),
            name: professional.name.as_str().to_owned(),
            active: professional.active,
            service_ids: professional
                .services
                .iter()
                .map(ServiceId::as_uuid)
                .collect(),
            shifts: intervals_of(&professional.shifts),
        };
        let day_off = |day_off: &DayOff| DayOffDto {
            id: day_off.id.as_uuid(),
            staff_id: day_off.staff.map(|staff| staff.as_uuid()),
            first_day: day_off.days.first().to_string(),
            last_day: day_off.days.last().to_string(),
            reason: day_off.reason.as_ref().map(|r| r.as_str().to_owned()),
        };
        Self {
            version: configuration.version,
            slug: settings.slug.as_str().to_owned(),
            time_zone: settings.time_zone.name().to_owned(),
            currency: settings.currency.as_str().to_owned(),
            settings: SettingsDto::new(settings),
            emails_available,
            opening_hours: intervals_of(&settings.opening_hours),
            services: business.services.iter().map(service).collect(),
            staff: business
                .staff
                .iter()
                .map(|m| staff(&m.professional))
                .collect(),
            days_off: configuration.pending_days_off(now).map(day_off).collect(),
        }
    }
}

#[derive(Serialize)]
pub(in crate::panel) struct ChangedDto {
    version: u64,
}

impl ChangedDto {
    pub(in crate::panel) const fn new(changed: &ConfigurationSaved) -> Self {
        Self {
            version: changed.version,
        }
    }
}

#[derive(Serialize)]
pub(in crate::panel) struct CreatedDto {
    id: Uuid,
    version: u64,
}

impl CreatedDto {
    pub(in crate::panel) const fn new(id: Uuid, changed: &ConfigurationSaved) -> Self {
        Self {
            id,
            version: changed.version,
        }
    }
}

#[derive(Serialize)]
pub(super) struct CreatedDayOffDto {
    id: Uuid,
    version: u64,
    affected_appointments: u64,
}

impl CreatedDayOffDto {
    pub(super) const fn new(id: Uuid, changed: &ConfigurationSaved) -> Self {
        Self {
            id,
            version: changed.version,
            affected_appointments: changed.affected_appointments,
        }
    }
}
