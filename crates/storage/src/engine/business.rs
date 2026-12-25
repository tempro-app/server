//! The configuration of a business, its stored bookings and the reads the
//! public API is built on.

use jiff::civil::{Time, Weekday};
use jiff::{SignedDuration, Timestamp};
use tempro_core::{
    AppointmentView, BookedService, BookingDetails, BookingId, BookingPolicy, BookingSource,
    BufferPolicy, Business, BusinessSettings, BusinessTimeZone, Currency, Customer, CustomerName,
    CustomerPolicy, DailyInterval, DisplayName, EmailAddress, EmailPreferences, IdempotencyRequest,
    LoadedAgenda, Locale, ManageTokenHash, Operation, PhoneNumber, Price, Professional,
    ReminderLead, Service, ServiceId, ServiceTiming, Slug, StaffId, StaffMember, StorageError,
    TenantId, TimeRange, WeeklySchedule,
};
use uuid::Uuid;

use super::configuration::days_of;
use super::{
    Engine, Step, claim_of, conclude, corrupt, loaded_from, replay_of, version_of, view_of,
};
use crate::business_session::{
    BookingKey, BookingRow, BusinessSession as _, IntervalRow, ServiceRow, SettingsRow,
};
use crate::configuration_session::ConfigurationSession as _;
use crate::session::{Backend, Session as _};

const WEEK: [Weekday; 7] = [
    Weekday::Monday,
    Weekday::Tuesday,
    Weekday::Wednesday,
    Weekday::Thursday,
    Weekday::Friday,
    Weekday::Saturday,
    Weekday::Sunday,
];

const WITHIN_WORKING_HOURS: &str = "within_working_hours";
const MAY_EXCEED_CLOSING: &str = "may_exceed_closing";

/// A stored value no domain constructor accepts. The value is not part of
/// the message: it may be personal data.
pub(super) fn invalid<E>(column: &'static str) -> impl FnOnce(E) -> StorageError {
    move |_| corrupt(format!("invalid {column}"))
}

fn minute_of(time: Time) -> i64 {
    i64::from(time.hour()) * 60 + i64::from(time.minute())
}

fn time_of(minute: i64) -> Result<Time, StorageError> {
    let part = |value: i64| i8::try_from(value).map_err(invalid("minute of the day"));
    Time::new(part(minute / 60)?, part(minute % 60)?, 0, 0).map_err(invalid("minute of the day"))
}

pub(super) fn intervals_of(schedule: &WeeklySchedule) -> Vec<IntervalRow> {
    WEEK.iter()
        .flat_map(|&weekday| {
            schedule
                .intervals_on(weekday)
                .iter()
                .map(move |interval| IntervalRow {
                    weekday: i64::from(weekday.to_monday_one_offset()),
                    start: minute_of(interval.start()),
                    end: minute_of(interval.end()),
                })
        })
        .collect()
}

fn schedule_of(
    rows: impl IntoIterator<Item = IntervalRow>,
) -> Result<WeeklySchedule, StorageError> {
    let mut schedule = WeeklySchedule::new();
    for row in rows {
        let weekday = i8::try_from(row.weekday)
            .map_err(invalid("weekday"))
            .and_then(|n| Weekday::from_monday_one_offset(n).map_err(invalid("weekday")))?;
        let interval = DailyInterval::new(time_of(row.start)?, time_of(row.end)?)
            .map_err(invalid("interval"))?;
        schedule
            .add_interval(weekday, interval)
            .map_err(invalid("interval"))?;
    }
    Ok(schedule)
}

pub(super) fn settings_row(settings: &BusinessSettings) -> SettingsRow {
    let policy = &settings.booking_policy;
    let customer = &settings.customer_policy;
    let emails = &settings.emails;
    SettingsRow {
        slug: settings.slug.as_str().to_owned(),
        name: settings.name.as_str().to_owned(),
        time_zone: settings.time_zone.name().to_owned(),
        currency: settings.currency.as_str().to_owned(),
        locale: settings.locale.as_str().to_owned(),
        slot_step: policy.step().as_secs(),
        buffer_policy: match policy.buffer_policy() {
            BufferPolicy::WithinWorkingHours => WITHIN_WORKING_HOURS,
            BufferPolicy::MayExceedClosing => MAY_EXCEED_CLOSING,
        }
        .to_owned(),
        min_advance: policy.min_advance().as_secs(),
        max_advance: policy.max_advance().as_secs(),
        min_notice: customer.min_notice().as_secs(),
        max_active_per_phone: i64::from(customer.max_active_per_phone()),
        email_confirmation: emails.confirmation,
        email_rescheduled: emails.rescheduled,
        email_cancelled: emails.cancelled,
        email_reminder_hours: emails.reminder.map(|lead| lead.hours().into()),
    }
}

pub(super) fn settings_of(
    row: &SettingsRow,
    hours: Vec<IntervalRow>,
) -> Result<BusinessSettings, StorageError> {
    let secs = SignedDuration::from_secs;
    let buffer_policy = match row.buffer_policy.as_str() {
        WITHIN_WORKING_HOURS => BufferPolicy::WithinWorkingHours,
        MAY_EXCEED_CLOSING => BufferPolicy::MayExceedClosing,
        _ => return Err(corrupt("invalid buffer_policy")),
    };
    let limit = u32::try_from(row.max_active_per_phone).map_err(invalid("max_active_per_phone"))?;
    Ok(BusinessSettings {
        slug: Slug::new(&row.slug).map_err(invalid("slug"))?,
        name: DisplayName::new(&row.name).map_err(invalid("business name"))?,
        time_zone: time_zone_of(row)?,
        currency: Currency::new(&row.currency).map_err(invalid("currency"))?,
        locale: Locale::new(&row.locale).map_err(invalid("locale"))?,
        opening_hours: schedule_of(hours)?,
        booking_policy: BookingPolicy::new(
            secs(row.slot_step),
            secs(row.min_advance),
            secs(row.max_advance),
            buffer_policy,
        )
        .map_err(invalid("booking policy"))?,
        customer_policy: CustomerPolicy::new(secs(row.min_notice), limit)
            .map_err(invalid("customer policy"))?,
        emails: preferences_of(row)?,
    })
}

pub(super) fn time_zone_of(row: &SettingsRow) -> Result<BusinessTimeZone, StorageError> {
    BusinessTimeZone::new(&row.time_zone).map_err(invalid("time_zone"))
}

pub(super) fn preferences_of(row: &SettingsRow) -> Result<EmailPreferences, StorageError> {
    let hours = row.email_reminder_hours.map(u8::try_from).transpose();
    let reminder = hours.map_err(invalid("email_reminder_hours"))?;
    let reminder = reminder.map(ReminderLead::new).transpose();
    Ok(EmailPreferences {
        confirmation: row.email_confirmation,
        rescheduled: row.email_rescheduled,
        cancelled: row.email_cancelled,
        reminder: reminder.map_err(invalid("email_reminder_hours"))?,
    })
}

fn service_of(row: &ServiceRow) -> Result<Service, StorageError> {
    let secs = SignedDuration::from_secs;
    Ok(Service {
        id: ServiceId::new(row.id),
        name: DisplayName::new(&row.name).map_err(invalid("service name"))?,
        timing: ServiceTiming::new(secs(row.duration), secs(row.buffer))
            .map_err(invalid("service timing"))?,
        price_minor: u32::try_from(row.price_minor).map_err(invalid("price_minor"))?,
        active: row.active,
    })
}

fn details_of(
    row: &BookingRow,
    appointment: AppointmentView,
    staff_name: Option<DisplayName>,
) -> Result<BookingDetails, StorageError> {
    let email = row.customer_email.as_deref().map(EmailAddress::new);
    Ok(BookingDetails {
        appointment,
        staff_name,
        service: BookedService {
            id: ServiceId::new(row.service),
            name: DisplayName::new(&row.service_name).map_err(invalid("service_name"))?,
            price: Price {
                amount_minor: u32::try_from(row.price_minor).map_err(invalid("price_minor"))?,
                currency: Currency::new(&row.currency).map_err(invalid("currency"))?,
            },
        },
        customer: Customer {
            name: CustomerName::new(&row.customer_name).map_err(invalid("customer_name"))?,
            phone: PhoneNumber::new(&row.customer_phone).map_err(invalid("customer_phone"))?,
            email: email.transpose().map_err(invalid("customer_email"))?,
        },
        source: BookingSource::parse(&row.source).ok_or_else(|| corrupt("invalid source"))?,
    })
}

impl<B: Backend> Engine<B> {
    pub(crate) async fn ping(&self) -> Result<(), StorageError> {
        self.backend.ping().await
    }

    pub(crate) async fn find_tenant(&self, slug: &Slug) -> Result<Option<TenantId>, StorageError> {
        // No tenant yet: the session is scoped to the nil one, which owns
        // nothing, and the slug table is the only one it can read.
        let mut session = self.backend.begin(Uuid::nil(), false).await?;
        let owner = session.slug_owner(slug.as_str()).await;
        let _ = session.rollback().await;
        Ok(owner?.map(TenantId::new))
    }

    pub(crate) async fn load_business(
        &self,
        tenant: TenantId,
    ) -> Result<Option<Business>, StorageError> {
        let mut session = self.backend.begin_snapshot(tenant.as_uuid()).await?;
        let business = Self::business_in(&mut session, tenant).await;
        let _ = session.rollback().await;
        business
    }

    pub(super) async fn business_in(
        session: &mut B::Session,
        tenant: TenantId,
    ) -> Result<Option<Business>, StorageError> {
        let Some(settings) = session.find_settings().await? else {
            return Ok(None);
        };
        let settings = settings_of(&settings, session.hours().await?)?;
        let services = session.services().await?;
        let (shifts, performs) = (session.shifts().await?, session.staff_services().await?);
        let (mut closed_days, mut absences) = (Vec::new(), Vec::new());
        for row in session.days_off().await? {
            let days = days_of(&row)?;
            match row.staff {
                Some(staff) => absences.push((staff, days)),
                None => closed_days.push(days),
            }
        }
        let mut staff = Vec::new();
        for row in session.staff().await? {
            let Some(name) = row.name else { continue };
            let own_shifts = shifts.iter().filter(|(owner, _)| *owner == row.id);
            let own_days_off = absences.iter().filter(|(owner, _)| *owner == row.id);
            let own_services = performs.iter().filter(|(owner, _)| *owner == row.id);
            staff.push(StaffMember {
                professional: Professional {
                    id: StaffId::new(row.id),
                    name: DisplayName::new(&name).map_err(invalid("staff name"))?,
                    active: row.active,
                    services: own_services.map(|(_, id)| ServiceId::new(*id)).collect(),
                    shifts: schedule_of(own_shifts.map(|(_, interval)| *interval))?,
                },
                config_version: version_of(row.config_version),
                days_off: own_days_off.map(|(_, days)| *days).collect(),
            });
        }
        Ok(Some(Business {
            tenant,
            settings,
            services: services.iter().map(service_of).collect::<Result<_, _>>()?,
            staff,
            closed_days,
        }))
    }

    pub(crate) async fn load_agendas(
        &self,
        tenant: TenantId,
        staff: &[StaffId],
        window: TimeRange,
    ) -> Result<Vec<LoadedAgenda>, StorageError> {
        let mut session = self.backend.begin(tenant.as_uuid(), false).await?;
        let agendas = Self::agendas_in(&mut session, staff, window).await;
        let _ = session.rollback().await;
        agendas
    }

    async fn agendas_in(
        session: &mut B::Session,
        staff: &[StaffId],
        window: TimeRange,
    ) -> Result<Vec<LoadedAgenda>, StorageError> {
        let (start, end) = (window.start().as_second(), window.end().as_second());
        let mut agendas = Vec::with_capacity(staff.len());
        for id in staff {
            let rows = session.load_active(id.as_uuid(), start, end).await?;
            agendas.push(loaded_from(&rows, None)?);
        }
        Ok(agendas)
    }

    pub(crate) async fn save_settings(
        &self,
        tenant: TenantId,
        settings: &BusinessSettings,
    ) -> Result<(), StorageError> {
        let mut session = self.backend.begin(tenant.as_uuid(), true).await?;
        let result = Self::save_settings_in(&mut session, tenant, settings).await;
        conclude(session, result.map(Step::Commit)).await
    }

    async fn save_settings_in(
        session: &mut B::Session,
        tenant: TenantId,
        settings: &BusinessSettings,
    ) -> Result<(), StorageError> {
        session.lock_config().await?;
        let slug = settings.slug.as_str();
        session.insert_slug(slug).await?;
        if session.slug_owner(slug).await? != Some(tenant.as_uuid()) {
            return Err(StorageError::SlugTaken);
        }
        session.upsert_settings(&settings_row(settings)).await?;
        session
            .replace_hours(&intervals_of(&settings.opening_hours))
            .await?;
        Self::bump_everyone(session).await?;
        session.bump_configuration().await?;
        Ok(())
    }

    pub(crate) async fn save_service(
        &self,
        tenant: TenantId,
        service: &Service,
    ) -> Result<(), StorageError> {
        let mut session = self.backend.begin(tenant.as_uuid(), true).await?;
        let result = Self::save_service_in(&mut session, service).await;
        conclude(session, result.map(Step::Commit)).await
    }

    async fn save_service_in(
        session: &mut B::Session,
        service: &Service,
    ) -> Result<(), StorageError> {
        session.lock_config().await?;
        Self::write_service(session, service).await?;
        session.bump_configuration().await?;
        Ok(())
    }

    /// Stores a service and bumps those who perform it.
    pub(super) async fn write_service(
        session: &mut B::Session,
        service: &Service,
    ) -> Result<(), StorageError> {
        let id = service.id.as_uuid();
        session
            .upsert_service(&ServiceRow {
                id,
                name: service.name.as_str().to_owned(),
                duration: service.timing.duration().as_secs(),
                buffer: service.timing.buffer_after().as_secs(),
                price_minor: i64::from(service.price_minor),
                active: service.active,
            })
            .await?;
        let performers = session.staff_services().await?;
        let affected = performers
            .into_iter()
            .filter(|(_, performed)| *performed == id)
            .map(|(staff, _)| staff);
        Self::bump_all(session, affected).await
    }

    pub(crate) async fn save_professional(
        &self,
        tenant: TenantId,
        professional: &Professional,
    ) -> Result<(), StorageError> {
        let mut session = self.backend.begin(tenant.as_uuid(), true).await?;
        let result = Self::save_professional_in(&mut session, professional).await;
        conclude(session, result.map(Step::Commit)).await
    }

    async fn save_professional_in(
        session: &mut B::Session,
        professional: &Professional,
    ) -> Result<(), StorageError> {
        session.lock_config().await?;
        Self::write_professional(session, professional).await?;
        session.bump_configuration().await?;
        Ok(())
    }

    /// Stores everything about a registered professional.
    pub(super) async fn write_professional(
        session: &mut B::Session,
        professional: &Professional,
    ) -> Result<(), StorageError> {
        let id = professional.id.as_uuid();
        Self::bump_all(session, [id]).await?;
        let services: Vec<Uuid> = professional
            .services
            .iter()
            .map(ServiceId::as_uuid)
            .collect();
        session
            .update_staff(id, professional.name.as_str(), professional.active)
            .await?;
        session
            .replace_shifts(id, &intervals_of(&professional.shifts))
            .await?;
        session.replace_staff_services(id, &services).await
    }

    /// Bumps the version of `staff`, given in ascending id order: each update
    /// locks its row, in the order the booking commands lock them.
    pub(super) async fn bump_all(
        session: &mut B::Session,
        staff: impl IntoIterator<Item = Uuid, IntoIter: Send>,
    ) -> Result<(), StorageError> {
        for id in staff {
            session
                .bump_config(id)
                .await?
                .ok_or(StorageError::NotFound)?;
        }
        Ok(())
    }

    /// Bumps every professional of the business. Returns who.
    pub(super) async fn bump_everyone(session: &mut B::Session) -> Result<Vec<Uuid>, StorageError> {
        let staff = session.staff().await?.into_iter().map(|row| row.id);
        let staff: Vec<_> = staff.collect();
        Self::bump_all(session, staff.iter().copied()).await?;
        Ok(staff)
    }

    pub(super) async fn bump_config_version_in(
        session: &mut B::Session,
        staff: StaffId,
    ) -> Result<u64, StorageError> {
        session.lock_config().await?;
        let version = session.bump_config(staff.as_uuid()).await?;
        session.bump_configuration().await?;
        version.map(version_of).ok_or(StorageError::NotFound)
    }

    pub(crate) async fn find_by_token(
        &self,
        tenant: TenantId,
        token: ManageTokenHash,
    ) -> Result<Option<BookingDetails>, StorageError> {
        self.find_details(tenant, BookingKey::Token(*token.as_bytes()))
            .await
    }

    pub(crate) async fn find_booking(
        &self,
        tenant: TenantId,
        booking: BookingId,
    ) -> Result<Option<BookingDetails>, StorageError> {
        self.find_details(tenant, BookingKey::Id(booking.as_uuid()))
            .await
    }

    async fn find_details(
        &self,
        tenant: TenantId,
        key: BookingKey,
    ) -> Result<Option<BookingDetails>, StorageError> {
        let mut session = self.backend.begin(tenant.as_uuid(), false).await?;
        let details = Self::details_in(&mut session, key).await;
        let _ = session.rollback().await;
        details
    }

    pub(super) async fn details_in(
        session: &mut B::Session,
        key: BookingKey,
    ) -> Result<Option<BookingDetails>, StorageError> {
        let Some(row) = session.find_booking(key).await? else {
            return Ok(None);
        };
        let entry = session
            .find_booking_entry(row.id)
            .await?
            .ok_or_else(|| corrupt("booking without an appointment"))?;
        let staff = session.staff().await?;
        let staff_name = staff
            .into_iter()
            .find(|member| member.id == entry.staff)
            .and_then(|member| member.name)
            .map(|name| DisplayName::new(&name).map_err(invalid("staff name")))
            .transpose()?;
        details_of(&row, view_of(&entry)?, staff_name).map(Some)
    }

    pub(crate) async fn find_replay(
        &self,
        tenant: TenantId,
        operation: Operation,
        request: &IdempotencyRequest,
        now: Timestamp,
    ) -> Result<Option<AppointmentView>, StorageError> {
        let claim = claim_of(operation, request, now);
        let mut session = self.backend.begin(tenant.as_uuid(), false).await?;
        let stored = session.find_key(&claim).await;
        let _ = session.rollback().await;
        stored?.map(|key| replay_of(&claim, key)).transpose()
    }
}
