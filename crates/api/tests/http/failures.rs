//! Failures of the server, and an adapter that provokes a rare one.

use std::any::Any;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use axum::body::Body;
use axum::http::Request;
use tempro_api::{BusinessStore, RoleSet};
use tempro_core::{AppointmentView, ManageTokenHash};
use tempro_core::{
    BookRequest, BookingDetails, BookingDirectory, BookingId, BookingStore, Business,
    BusinessDirectory, CancelRequest, CommandOutcome, Entropy, EntropyError, IdempotencyRequest,
    LoadedAgenda, Operation, RescheduleRequest, Slug, StaffId, StorageError, StorageHealth,
    TenantId, TimeRange,
};

use super::common::support::{Store, sqlite};
use super::common::{Api, PHONE, router_with, send};

pub(super) async fn a_closed_database_reveals_nothing<S>(store: S)
where
    S: Store + BusinessStore + Closable,
{
    let api = Api::new(store.clone(), 1).await;
    let (_, token) = api.booked(PHONE, "2030-03-04T09:00:00Z").await;
    let ready = || {
        Request::get("/readyz")
            .body(Body::empty())
            .expect("request")
    };
    send(&api.router, ready()).await.ok(200);

    store.close().await;
    let start = "2030-03-04T10:00:00Z";
    for reply in [
        api.get("").await,
        api.availability("&from=2030-03-04").await,
        api.book(&api.booking(PHONE, start)).await,
        api.view(&token).await,
        api.cancel(&token).await,
        api.reschedule(&token, start).await,
    ] {
        assert_eq!(reply.code(), (500, "internal_error"));
        let message = &reply.body["error"]["message"];
        assert_eq!(message, "Something went wrong on the server.");
    }
    let body = send(&api.router, ready()).await.ok(503);
    assert_eq!(body["status"], "not_ready");
}

pub(super) async fn a_busy_pool_is_not_an_outage<S>(store: S)
where
    S: Store + BusinessStore + Closable,
{
    let api = Api::new(store.clone(), 1).await;
    let _held = store.saturate().await;
    let ready = Request::get("/readyz").body(Body::empty());
    send(&api.router, ready.expect("request")).await.ok(200);
    let reply = api.get("").await;
    assert_eq!(reply.code(), (503, "temporarily_unavailable"));
}

/// Control over the connections of an adapter.
pub(super) trait Closable {
    /// Closes them, so every later statement fails.
    fn close(&self) -> impl Future<Output = ()> + Send;
    /// Takes every connection of the pool.
    fn saturate(&self) -> impl Future<Output = Vec<Box<dyn Any + Send>>> + Send;
}

impl Closable for tempro_storage::SqliteStore {
    async fn close(&self) {
        self.close().await;
    }

    async fn saturate(&self) -> Vec<Box<dyn Any + Send>> {
        let mut held: Vec<Box<dyn Any + Send>> = Vec::new();
        for _ in 0..self.pool().options().get_max_connections() {
            held.push(Box::new(self.pool().acquire().await.expect("connection")));
        }
        held
    }
}

impl Closable for tempro_storage::PostgresStore {
    async fn close(&self) {
        self.close().await;
    }

    async fn saturate(&self) -> Vec<Box<dyn Any + Send>> {
        let mut held: Vec<Box<dyn Any + Send>> = Vec::new();
        for _ in 0..self.pool().options().get_max_connections() {
            held.push(Box::new(self.pool().acquire().await.expect("connection")));
        }
        held
    }
}

struct Broken;

impl Entropy for Broken {
    fn random(&self) -> Result<[u8; 32], EntropyError> {
        Err(EntropyError)
    }
}

#[tokio::test]
async fn nothing_is_booked_without_randomness() {
    let env = sqlite().await;
    let mut api = Api::new(env.store.clone(), 1).await;
    (api.router, _) = router_with(env.store.clone(), Arc::new(Broken), RoleSet::all());
    let reply = api.book(&api.booking(PHONE, "2030-03-04T09:00:00Z")).await;
    assert_eq!(reply.code(), (500, "internal_error"));
}

#[tokio::test]
async fn only_the_api_role_serves_businesses() {
    let env = sqlite().await;
    let mut api = Api::new(env.store.clone(), 1).await;
    for (roles, expected) in [
        ("api", (200, "")),
        ("realtime,worker,hub", (404, "not_found")),
    ] {
        let roles = roles.parse().expect("roles");
        (api.router, _) = router_with(env.store.clone(), Arc::new(Broken), roles);
        assert_eq!(api.get("").await.code(), expected);
        let ready = Request::get("/readyz").body(Body::empty());
        send(&api.router, ready.expect("request")).await.ok(200);
    }
}

/// Pretends the configuration changed right before the next `changes`
/// commands locked it.
#[derive(Clone)]
pub(super) struct Reconfigured<S> {
    pub(super) store: S,
    pub(super) changes: Arc<AtomicU32>,
}

impl<S> Reconfigured<S> {
    fn check(&self, expected: u64) -> Result<(), StorageError> {
        let left = |n: u32| n.checked_sub(1);
        match self
            .changes
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, left)
        {
            Ok(_) => Err(StorageError::StaleConfiguration {
                expected,
                current: expected + 1,
            }),
            Err(_) => Ok(()),
        }
    }
}

impl<S: BookingStore> BookingStore for Reconfigured<S> {
    async fn book(&self, request: BookRequest) -> Result<CommandOutcome, StorageError> {
        self.check(request.candidates[0].config_version)?;
        self.store.book(request).await
    }

    async fn reschedule(&self, r: RescheduleRequest) -> Result<CommandOutcome, StorageError> {
        self.check(r.staff.config_version)?;
        self.store.reschedule(r).await
    }

    async fn cancel(&self, request: CancelRequest) -> Result<CommandOutcome, StorageError> {
        self.store.cancel(request).await
    }
}

impl<S: BusinessDirectory> BusinessDirectory for Reconfigured<S> {
    async fn find_tenant(&self, slug: &Slug) -> Result<Option<TenantId>, StorageError> {
        self.store.find_tenant(slug).await
    }

    async fn load_business(&self, tenant: TenantId) -> Result<Option<Business>, StorageError> {
        self.store.load_business(tenant).await
    }

    async fn load_agendas(
        &self,
        tenant: TenantId,
        staff: Vec<StaffId>,
        window: TimeRange,
    ) -> Result<Vec<LoadedAgenda>, StorageError> {
        self.store.load_agendas(tenant, staff, window).await
    }
}

impl<S: BookingDirectory> BookingDirectory for Reconfigured<S> {
    async fn find_by_token(
        &self,
        tenant: TenantId,
        token: ManageTokenHash,
    ) -> Result<Option<BookingDetails>, StorageError> {
        self.store.find_by_token(tenant, token).await
    }

    async fn find_booking(
        &self,
        tenant: TenantId,
        booking: BookingId,
    ) -> Result<Option<BookingDetails>, StorageError> {
        self.store.find_booking(tenant, booking).await
    }

    async fn find_replay(
        &self,
        tenant: TenantId,
        operation: Operation,
        request: IdempotencyRequest,
        now: jiff::Timestamp,
    ) -> Result<Option<AppointmentView>, StorageError> {
        self.store
            .find_replay(tenant, operation, request, now)
            .await
    }
}

impl<S: StorageHealth> StorageHealth for Reconfigured<S> {
    async fn ping(&self) -> Result<(), StorageError> {
        self.store.ping().await
    }
}
