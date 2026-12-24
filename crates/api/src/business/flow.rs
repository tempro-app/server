//! The use cases of the public booking API, over the storage ports.
//!
//! Storage re-validates everything inside its transaction; what is computed
//! here (openings, ranked candidates) may be slightly stale and can only
//! cause a rejection.

use std::net::IpAddr;

use jiff::Timestamp;
use jiff::civil::Date;
use tempro_core::{
    Appointment, AppointmentId, AppointmentView, BookRequest, BookingChange, BookingDetails,
    BookingId, BookingRecord, BookingSource, Business, BusinessTimeZone, Caller, CancelRequest,
    Candidate, Customer, DayOpenings, EntryStatus, IdempotencyKey, IdempotencyRequest, ManageToken,
    NewJob, Operation, PayloadHash, Rejection, RescheduleRequest, Service, ServiceId,
    ServiceTiming, Slug, StaffConfig, StaffId, StaffMember, StorageError, TenantId, Verification,
    VerificationToken, book_payload_hash, cancel_payload_hash, openings, reschedule_payload_hash,
};

use super::dto::DayDto;
use super::{BusinessApi, BusinessStore};
use crate::error::ApiError;

/// How often a command runs again because the configuration changed between
/// reading it and locking it.
const CONFIGURATION_ATTEMPTS: u32 = 4;

/// Consecutive business dates.
#[derive(Debug, Clone, Copy)]
pub(super) struct Period {
    pub(super) first: Date,
    pub(super) days: u8,
}

/// A validated request to book.
pub(super) struct BookCommand {
    pub(super) service: ServiceId,
    pub(super) staff: Option<StaffId>,
    pub(super) start: Timestamp,
    pub(super) customer: Customer,
    /// Proof of a person. Not part of what is booked: a repeated request may
    /// carry another one.
    pub(super) verification: Option<VerificationToken>,
}

/// A booking just made (with its token) or replayed (without it).
pub(super) struct Booked {
    pub(super) details: BookingDetails,
    pub(super) token: Option<ManageToken>,
    pub(super) time_zone: BusinessTimeZone,
}

/// A booking opened with a valid manage token.
pub(super) struct Managed {
    pub(super) details: BookingDetails,
    pub(super) time_zone: BusinessTimeZone,
    tenant: TenantId,
    now: Timestamp,
}

impl Managed {
    fn idempotency(
        &self,
        key: Option<IdempotencyKey>,
        payload_hash: PayloadHash,
    ) -> Option<IdempotencyRequest> {
        key.map(|key| IdempotencyRequest {
            key,
            caller: Caller::Customer(self.details.appointment.booking),
            payload_hash,
        })
    }

    fn jobs<S>(
        &self,
        api: &BusinessApi<S>,
        business: &Business,
        change: BookingChange,
    ) -> Result<Vec<NewJob>, ApiError> {
        let (customer, booking) = (&self.details.customer, self.details.appointment.booking);
        api.email_jobs(business, customer, booking, change, self.now)
    }

    fn with(mut self, appointment: AppointmentView) -> Self {
        self.details.appointment = appointment;
        self
    }
}

/// The secret and the identifiers of a new booking.
struct Identity {
    token: ManageToken,
    booking: BookingId,
    appointment: AppointmentId,
}

/// What to list or validate: a service of `timing` with any of `staff`.
struct Wanted<'a> {
    staff: Vec<&'a StaffMember>,
    timing: ServiceTiming,
    /// The appointment being moved, which does not block itself.
    except: Option<Appointment>,
}

impl<S: BusinessStore> BusinessApi<S> {
    async fn tenant(&self, slug: &str) -> Result<TenantId, ApiError> {
        let slug = Slug::new(slug).map_err(|_| ApiError::BUSINESS_NOT_FOUND)?;
        self.store
            .find_tenant(&slug)
            .await?
            .ok_or(ApiError::BUSINESS_NOT_FOUND)
    }

    async fn load(&self, tenant: TenantId) -> Result<Business, ApiError> {
        self.store
            .load_business(tenant)
            .await?
            .ok_or(ApiError::BUSINESS_NOT_FOUND)
    }

    pub(crate) async fn business(&self, slug: &str) -> Result<Business, ApiError> {
        self.load(self.tenant(slug).await?).await
    }

    pub(super) async fn availability(
        &self,
        business: &Business,
        service: ServiceId,
        staff: Option<StaffId>,
        period: Period,
    ) -> Result<Vec<DayOpenings<StaffId>>, ApiError> {
        let wanted = Wanted::service(business, find_service(business, service)?, staff)?;
        self.openings(business, &wanted, period, self.clock.now())
            .await
    }

    async fn openings(
        &self,
        business: &Business,
        wanted: &Wanted<'_>,
        period: Period,
        now: Timestamp,
    ) -> Result<Vec<DayOpenings<StaffId>>, ApiError> {
        let calendar = business.calendar();
        let last = core::iter::successors(Some(period.first), |date| date.tomorrow().ok())
            .take(period.days.into())
            .last()
            .unwrap_or(period.first);
        // Dates at the end of the calendar cannot be resolved.
        let window = calendar
            .agenda_window(period.first, last, &wanted.timing)
            .map_err(|_| ApiError::INVALID_REQUEST)?;
        let ids = wanted.staff.iter().map(|m| m.professional.id).collect();
        let mut agendas = self
            .store
            .load_agendas(business.tenant, ids, window)
            .await?;
        for agenda in &mut agendas {
            agenda.appointments.retain(|a| Some(*a) != wanted.except);
        }
        let candidates: Vec<Candidate<'_, StaffId>> = wanted
            .staff
            .iter()
            .zip(&agendas)
            .map(|(member, agenda)| Candidate {
                id: member.professional.id,
                offers_service: true,
                agenda: agenda.agenda(&member.professional.shifts, &member.days_off),
            })
            .collect();
        openings(
            &calendar,
            &candidates,
            &wanted.timing,
            now,
            period.first,
            period.days.into(),
        )
        .map_err(|error| ApiError::internal(&error))
    }

    /// The openings of the business date of `start`.
    async fn openings_around(
        &self,
        business: &Business,
        wanted: &Wanted<'_>,
        start: Timestamp,
        now: Timestamp,
    ) -> Result<DayOpenings<StaffId>, ApiError> {
        let first = business.calendar().date_of(start);
        let days = self
            .openings(business, wanted, Period { first, days: 1 }, now)
            .await?;
        days.into_iter().next().ok_or(ApiError::INVALID_REQUEST)
    }

    /// The response to a start the engine or the guard rejected.
    async fn rejected(
        &self,
        rejection: Rejection,
        business: &Business,
        wanted: &Wanted<'_>,
        start: Timestamp,
        now: Timestamp,
    ) -> ApiError {
        if matches!(rejection, Rejection::TooSoon | Rejection::TooFarAhead) {
            return ApiError::OUTSIDE_BOOKING_WINDOW;
        }
        match self.openings_around(business, wanted, start, now).await {
            Ok(day) => {
                let zone = business.settings.time_zone.zone();
                ApiError::slot_unavailable(DayDto::new(&day, zone))
            }
            Err(error) => error,
        }
    }

    pub(super) async fn book(
        &self,
        slug: &str,
        command: &BookCommand,
        key: Option<IdempotencyKey>,
        client: Option<IpAddr>,
    ) -> Result<Booked, ApiError> {
        let tenant = self.tenant(slug).await?;
        let idempotency = key.map(|key| IdempotencyRequest {
            key,
            caller: Caller::Anonymous,
            payload_hash: book_payload_hash(
                command.service,
                command.staff,
                command.start,
                &command.customer,
            ),
        });
        // Before anything is validated: the slot or the service of the first
        // request may be gone by now, and its verification is spent.
        if let Some(replay) = self.replayed_booking(tenant, idempotency).await? {
            return Ok(replay);
        }
        if let Err(refused) = self.verify(tenant, command, key, client).await {
            // An identical request may have booked in the meantime.
            let replay = self.replayed_booking(tenant, idempotency).await?;
            return replay.ok_or(refused);
        }
        // An identical request that finishes from here on is found by the
        // command itself, which claims the key before anything else.
        let now = self.clock.now();
        self.book_new(tenant, command, idempotency, now).await
    }

    /// Makes sure a person is booking, where the server asks for it.
    async fn verify(
        &self,
        tenant: TenantId,
        command: &BookCommand,
        key: Option<IdempotencyKey>,
        client: Option<IpAddr>,
    ) -> Result<(), ApiError> {
        let Some(verifier) = self.protection.verifier() else {
            return Ok(());
        };
        let token = command.verification.as_ref();
        let request = Verification {
            token: token.ok_or(ApiError::VERIFICATION_FAILED)?,
            tenant,
            key,
            client,
        };
        Ok(verifier.verify(request).await?)
    }

    async fn replayed_booking(
        &self,
        tenant: TenantId,
        idempotency: Option<IdempotencyRequest>,
    ) -> Result<Option<Booked>, ApiError> {
        let Some(idempotency) = idempotency else {
            return Ok(None);
        };
        let now = self.clock.now();
        let found = self
            .store
            .find_replay(tenant, Operation::Book, idempotency, now)
            .await?;
        match found {
            Some(appointment) => self.stored(tenant, appointment).await.map(Some),
            None => Ok(None),
        }
    }

    /// The stored booking of a replayed command, as the command left it.
    async fn stored(
        &self,
        tenant: TenantId,
        appointment: AppointmentView,
    ) -> Result<Booked, ApiError> {
        let details = self
            .store
            .find_booking(tenant, appointment.booking)
            .await?
            .ok_or_else(|| ApiError::internal(&"replayed booking without a row"))?;
        Ok(Booked {
            details: BookingDetails {
                appointment,
                ..details
            },
            token: None,
            time_zone: self.load(tenant).await?.settings.time_zone,
        })
    }

    async fn book_new(
        &self,
        tenant: TenantId,
        command: &BookCommand,
        idempotency: Option<IdempotencyRequest>,
        now: Timestamp,
    ) -> Result<Booked, ApiError> {
        let identity = self.identity()?;
        let change = BookingChange::Booked(command.start);
        for _ in 0..CONFIGURATION_ATTEMPTS {
            let business = self.load(tenant).await?;
            let customer = &command.customer;
            let jobs = self.email_jobs(&business, customer, identity.booking, change, now)?;
            let service = find_service(&business, command.service)?;
            let wanted = Wanted::service(&business, service, command.staff)?;
            let start = command.start;
            let day = self.openings_around(&business, &wanted, start, now).await?;
            let candidates = wanted.candidates(&day, start);
            if candidates.is_empty() {
                let taken = Rejection::Taken;
                return Err(self.rejected(taken, &business, &wanted, start, now).await);
            }
            let record = BookingRecord {
                service: business.booked(service),
                customer: customer.clone(),
                source: BookingSource::Online,
                manage_token: identity.token.hash(),
                policy: business.settings.customer_policy,
            };
            let request = BookRequest {
                tenant,
                calendar: business.calendar(),
                service: service.timing,
                now,
                start,
                booking: identity.booking,
                appointment: identity.appointment,
                candidates,
                record: Some(record.clone()),
                idempotency,
                jobs,
            };
            match self.store.book(request).await {
                Ok(outcome) if outcome.replayed => {
                    return self.stored(tenant, outcome.appointment).await;
                }
                // Built from memory: once committed, nothing may fail before
                // the customer has the token.
                Ok(outcome) => {
                    let view = outcome.appointment;
                    tracing::info!(
                        tenant = %tenant.as_uuid(),
                        booking = %view.booking.as_uuid(),
                        "booking created"
                    );
                    let member = wanted
                        .staff
                        .iter()
                        .find(|m| m.professional.id == view.staff);
                    return Ok(Booked {
                        details: BookingDetails {
                            appointment: view,
                            staff_name: member.map(|m| m.professional.name.clone()),
                            service: record.service,
                            customer: record.customer,
                            source: record.source,
                        },
                        token: Some(identity.token),
                        time_zone: business.settings.time_zone.clone(),
                    });
                }
                Err(StorageError::StaleConfiguration { .. }) => {}
                Err(StorageError::Rejected(rejection)) => {
                    return Err(self
                        .rejected(rejection, &business, &wanted, start, now)
                        .await);
                }
                Err(error) => return Err(error.into()),
            }
        }
        Err(ApiError::TEMPORARILY_UNAVAILABLE)
    }

    fn identity(&self) -> Result<Identity, ApiError> {
        let token = self.random()?;
        let [booking, appointment] = self.random_ids()?;
        Ok(Identity {
            token: ManageToken::from_random(token),
            booking: BookingId::new(booking),
            appointment: AppointmentId::new(appointment),
        })
    }

    /// Opens the booking of a manage token. Every way a token can be wrong
    /// gives the same answer.
    pub(super) async fn manage(
        &self,
        slug: &str,
        token: Option<&ManageToken>,
    ) -> Result<Managed, ApiError> {
        let tenant = self.tenant(slug).await?;
        let now = self.clock.now();
        let token = token.ok_or(ApiError::INVALID_MANAGE_TOKEN)?;
        let details = self
            .store
            .find_by_token(tenant, token.hash())
            .await?
            .filter(|details| details.token_is_live(now))
            .ok_or(ApiError::INVALID_MANAGE_TOKEN)?;
        Ok(Managed {
            details,
            time_zone: self.load(tenant).await?.settings.time_zone,
            tenant,
            now,
        })
    }

    pub(super) async fn cancel(
        &self,
        managed: Managed,
        key: Option<IdempotencyKey>,
    ) -> Result<Managed, ApiError> {
        let business = self.load(managed.tenant).await?;
        let jobs = managed.jobs(self, &business, BookingChange::Cancelled)?;
        // A repeated request replays inside the command: an already
        // cancelled booking has nothing left to validate.
        let outcome = self
            .store
            .cancel(CancelRequest {
                tenant: managed.tenant,
                appointment: managed.details.appointment.id,
                now: managed.now,
                customer_policy: Some(business.settings.customer_policy),
                idempotency: managed.idempotency(key, cancel_payload_hash()),
                jobs,
            })
            .await?;
        Ok(managed.with(outcome.appointment))
    }

    pub(super) async fn reschedule(
        &self,
        managed: Managed,
        start: Timestamp,
        key: Option<IdempotencyKey>,
    ) -> Result<Managed, ApiError> {
        let Some(idempotency) = managed.idempotency(key, reschedule_payload_hash(start)) else {
            let moved = self.move_to(&managed, start, None).await?;
            return Ok(managed.with(moved));
        };
        let replay = self
            .store
            .find_replay(
                managed.tenant,
                Operation::Reschedule,
                idempotency,
                managed.now,
            )
            .await?;
        let moved = match replay {
            Some(moved) => moved,
            None => self.move_to(&managed, start, Some(idempotency)).await?,
        };
        Ok(managed.with(moved))
    }

    async fn move_to(
        &self,
        managed: &Managed,
        start: Timestamp,
        idempotency: Option<IdempotencyRequest>,
    ) -> Result<AppointmentView, ApiError> {
        let (current, now) = (managed.details.appointment, managed.now);
        // The booking keeps the duration and buffer it was made with.
        let timing = ServiceTiming::new(
            current.appointment.service_range().duration(),
            current.appointment.buffer_after(),
        )
        .map_err(|error| ApiError::internal(&error))?;
        for _ in 0..CONFIGURATION_ATTEMPTS {
            let business = self.load(managed.tenant).await?;
            let jobs = managed.jobs(self, &business, BookingChange::Rescheduled(start))?;
            let wanted = Wanted {
                staff: business
                    .active_staff()
                    .filter(|m| m.professional.id == current.staff)
                    .collect(),
                timing,
                except: Some(current.appointment),
            };
            let Some(member) = wanted.staff.first() else {
                // No command runs, so its first two checks are made here.
                if current.status == EntryStatus::Cancelled {
                    return Err(ApiError::BOOKING_CANCELLED);
                }
                let policy = business.settings.customer_policy;
                if !policy.allows_change(now, current.appointment.start()) {
                    return Err(ApiError::NOTICE_TOO_SHORT);
                }
                let taken = Rejection::Taken;
                return Err(self.rejected(taken, &business, &wanted, start, now).await);
            };
            let request = RescheduleRequest {
                tenant: managed.tenant,
                appointment: current.id,
                calendar: business.calendar(),
                staff: member.config(),
                service: None,
                now,
                start,
                customer_policy: Some(business.settings.customer_policy),
                idempotency,
                jobs,
            };
            match self.store.reschedule(request).await {
                Ok(outcome) => return Ok(outcome.appointment),
                Err(StorageError::StaleConfiguration { .. }) => {}
                Err(StorageError::Rejected(rejection)) => {
                    return Err(self
                        .rejected(rejection, &business, &wanted, start, now)
                        .await);
                }
                Err(error) => return Err(error.into()),
            }
        }
        Err(ApiError::TEMPORARILY_UNAVAILABLE)
    }
}

fn find_service(business: &Business, id: ServiceId) -> Result<&Service, ApiError> {
    business
        .active_services()
        .find(|service| service.id == id)
        .ok_or(ApiError::SERVICE_NOT_FOUND)
}

impl<'a> Wanted<'a> {
    /// `service` with the chosen professional or with anyone who performs it.
    fn service(
        business: &'a Business,
        service: &Service,
        staff: Option<StaffId>,
    ) -> Result<Self, ApiError> {
        let performers = business.performers(service.id, staff);
        if staff.is_some() && performers.is_empty() {
            return Err(ApiError::STAFF_NOT_FOUND);
        }
        Ok(Self {
            staff: performers,
            timing: service.timing,
            except: None,
        })
    }

    /// The professionals to try at `start`: the ranked ones of the open slot.
    /// When it is not open, everyone, so the command finds out why.
    fn candidates(&self, day: &DayOpenings<StaffId>, start: Timestamp) -> Vec<StaffConfig> {
        let slot = day.slots.iter().find(|slot| slot.start == start);
        let everyone = || self.staff.iter().map(|m| m.professional.id).collect();
        let ranked: Vec<StaffId> = slot.map_or_else(everyone, |s| s.professionals.clone());
        ranked
            .iter()
            .filter_map(|id| self.staff.iter().find(|m| m.professional.id == *id))
            .map(|member| member.config())
            .collect()
    }
}
