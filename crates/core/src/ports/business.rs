//! Ports for the configuration of a business and its stored bookings.

use core::future::Future;

use jiff::Timestamp;

use super::{AppointmentView, IdempotencyRequest, LoadedAgenda, Operation, StorageError};
use crate::booking::BookingDetails;
use crate::business::{Business, BusinessSettings, Professional, Service, Slug};
use crate::configuration::{Configuration, ConfigurationChange, ConfigurationSaved};
use crate::ids::{BookingId, StaffId, TenantId, UserId};
use crate::manage_token::ManageTokenHash;
use crate::settings::SettingsChange;
use crate::time_range::TimeRange;

/// Reads of the business configuration.
pub trait BusinessDirectory: Send + Sync {
    /// The tenant behind a public slug.
    ///
    /// # Errors
    /// A backend failure.
    fn find_tenant(
        &self,
        slug: &Slug,
    ) -> impl Future<Output = Result<Option<TenantId>, StorageError>> + Send;

    /// The whole configuration of a business with the version of every
    /// professional, read at one instant (one transaction, one snapshot).
    /// `None` when the business has no settings yet.
    ///
    /// # Errors
    /// [`StorageError::Corrupt`] or a backend failure.
    fn load_business(
        &self,
        tenant: TenantId,
    ) -> impl Future<Output = Result<Option<Business>, StorageError>> + Send;

    /// [`super::AgendaReader::load_agenda`] for several professionals in one
    /// transaction, in the order of `staff`.
    ///
    /// # Errors
    /// [`StorageError::Corrupt`] or a backend failure.
    fn load_agendas(
        &self,
        tenant: TenantId,
        staff: Vec<StaffId>,
        window: TimeRange,
    ) -> impl Future<Output = Result<Vec<LoadedAgenda>, StorageError>> + Send;
}

/// Writes of the business configuration. Each one is a transaction that
/// locks and bumps the configuration version of every professional it
/// affects, and that of the business. The last one wins: for the operator and
/// the demo data. The panel uses [`ConfigurationStore`].
pub trait BusinessConfigStore: Send + Sync {
    /// Creates or replaces the settings of an existing tenant. Affects every
    /// professional. The slug cannot change once set.
    ///
    /// # Errors
    /// [`StorageError::NotFound`] for an unknown tenant,
    /// [`StorageError::SlugTaken`] or a backend failure.
    fn save_settings(
        &self,
        tenant: TenantId,
        settings: BusinessSettings,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    /// Creates or replaces a service. Affects the professionals who perform
    /// it.
    ///
    /// # Errors
    /// [`StorageError::NotFound`] for an unknown tenant, or a backend failure.
    fn save_service(
        &self,
        tenant: TenantId,
        service: Service,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    /// Replaces the name, services and shifts of a registered professional.
    ///
    /// # Errors
    /// [`StorageError::NotFound`] for an unknown professional or service, or
    /// a backend failure.
    fn save_professional(
        &self,
        tenant: TenantId,
        professional: Professional,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
}

/// The configuration of a business for its panel: what [`BusinessDirectory`]
/// reads plus what is private, and changes that never overwrite those of
/// somebody else.
pub trait ConfigurationStore: Send + Sync {
    /// The whole configuration with its version, read at one instant. `None`
    /// when the business has no settings yet.
    ///
    /// # Errors
    /// [`StorageError::Corrupt`] or a backend failure.
    fn load_configuration(
        &self,
        tenant: TenantId,
    ) -> impl Future<Output = Result<Option<Configuration>, StorageError>> + Send;

    /// Makes one change if the configuration still has the version `based_on`,
    /// which is compared under the lock every configuration write takes. Bumps
    /// that version and those of the professionals the change affects.
    ///
    /// No appointment changes. After a day off is stored no booking falls on
    /// it, and the returned count has the active appointments that start on it
    /// and have not begun.
    ///
    /// # Errors
    /// [`StorageError::StaleVersion`] for another version,
    /// [`StorageError::LimitExceeded`], [`StorageError::NotFound`] for an
    /// unknown business or for a service, professional or day off that is not
    /// of the business, [`StorageError::UnknownService`] for a service of a
    /// professional, or a backend failure. Nothing is written then, except
    /// perhaps after [`StorageError::OutcomeUnknown`].
    fn change_configuration(
        &self,
        tenant: TenantId,
        based_on: u64,
        change: ConfigurationChange,
    ) -> impl Future<Output = Result<ConfigurationSaved, StorageError>> + Send;

    /// Replaces the settings for the member `actor`, if
    /// [`Team::check_manager`](crate::Team::check_manager) accepts it on what is
    /// stored once the change has its turn: what `actor` was when they asked
    /// for it does not count. Bumps the version of the configuration, and those
    /// of every professional only if
    /// [`SettingsChange::affects_bookings`]. No appointment changes.
    ///
    /// # Errors
    /// [`StorageError::StaleVersion`] for another version than `based_on`,
    /// [`StorageError::LimitExceeded`], [`StorageError::Team`] when `actor` may
    /// not, [`StorageError::NotFound`] without settings, or a backend failure.
    /// Nothing is written then, except perhaps after
    /// [`StorageError::OutcomeUnknown`].
    fn change_settings(
        &self,
        tenant: TenantId,
        actor: UserId,
        based_on: u64,
        change: SettingsChange,
    ) -> impl Future<Output = Result<ConfigurationSaved, StorageError>> + Send;
}

/// Reads of stored bookings.
pub trait BookingDirectory: Send + Sync {
    /// The booking managed by a token, within the tenant. Expiry is the
    /// caller's check ([`BookingDetails::token_is_live`]).
    ///
    /// # Errors
    /// [`StorageError::Corrupt`] or a backend failure.
    fn find_by_token(
        &self,
        tenant: TenantId,
        token: ManageTokenHash,
    ) -> impl Future<Output = Result<Option<BookingDetails>, StorageError>> + Send;

    /// A booking by its identifier.
    ///
    /// # Errors
    /// [`StorageError::Corrupt`] or a backend failure.
    fn find_booking(
        &self,
        tenant: TenantId,
        booking: BookingId,
    ) -> impl Future<Output = Result<Option<BookingDetails>, StorageError>> + Send;

    /// The stored response of an earlier identical command, without running
    /// anything. Callers ask before validating a repeated request against the
    /// current configuration and agenda, which may have changed since.
    ///
    /// # Errors
    /// [`StorageError::PayloadMismatch`] when the live key was used with
    /// another payload, [`StorageError::Corrupt`] or a backend failure.
    fn find_replay(
        &self,
        tenant: TenantId,
        operation: Operation,
        request: IdempotencyRequest,
        now: Timestamp,
    ) -> impl Future<Output = Result<Option<AppointmentView>, StorageError>> + Send;
}

/// Whether the database answers.
pub trait StorageHealth: Send + Sync {
    /// Reaches the database itself: a round trip to the server, or a read of
    /// the file. It does not compete with the commands for a connection: a
    /// busy adapter still answers.
    ///
    /// # Errors
    /// A backend failure.
    fn ping(&self) -> impl Future<Output = Result<(), StorageError>> + Send;
}
