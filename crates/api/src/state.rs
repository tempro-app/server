//! Shared application state injected into handlers.

use std::fmt;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tempro_core::StorageHealth;

use crate::role::RoleSet;

/// Whether the process accepts new traffic (served by `/readyz`).
///
/// The process lifecycle sets it once the listener is bound and clears it as
/// soon as a graceful shutdown begins. Whether the database answers is a
/// separate check ([`AppState::with_database`]).
#[derive(Debug, Clone, Default)]
pub struct Readiness(Arc<AtomicBool>);

impl Readiness {
    /// Marks the process as ready (or not) to receive traffic.
    pub fn set(&self, ready: bool) {
        self.0.store(ready, Ordering::Release);
    }

    /// Whether the process is ready to receive traffic.
    #[must_use]
    pub fn is_ready(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// How long `/readyz` waits for the database before reporting it as down.
pub(crate) const DATABASE_TIMEOUT: Duration = Duration::from_secs(2);

type Check = Pin<Box<dyn Future<Output = bool> + Send>>;

/// Asks the database whether it answers, whatever the adapter.
#[derive(Clone)]
pub(crate) struct DatabaseProbe(Arc<dyn Fn() -> Check + Send + Sync>);

impl DatabaseProbe {
    fn new<S: StorageHealth + Clone + 'static>(store: S) -> Self {
        Self(Arc::new(move || {
            let store = store.clone();
            Box::pin(async move {
                match tokio::time::timeout(DATABASE_TIMEOUT, store.ping()).await {
                    Ok(Ok(())) => true,
                    Ok(Err(error)) => {
                        tracing::warn!(%error, "the database is not reachable");
                        false
                    }
                    Err(_) => {
                        tracing::warn!(timeout = ?DATABASE_TIMEOUT, "the database does not answer");
                        false
                    }
                }
            })
        }))
    }

    pub(crate) async fn is_up(&self) -> bool {
        (self.0)().await
    }
}

impl fmt::Debug for DatabaseProbe {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DatabaseProbe")
    }
}

/// State shared by every request handler.
#[derive(Debug, Clone)]
pub struct AppState {
    pub(crate) version: &'static str,
    pub(crate) roles: RoleSet,
    pub(crate) readiness: Readiness,
    pub(crate) database: Option<DatabaseProbe>,
}

impl AppState {
    /// Creates the state for a process running `roles`, starting not ready.
    #[must_use]
    pub fn new(version: &'static str, roles: RoleSet) -> Self {
        Self {
            version,
            roles,
            readiness: Readiness::default(),
            database: None,
        }
    }

    /// Makes `/readyz` also check that `store` answers.
    #[must_use]
    pub fn with_database<S: StorageHealth + Clone + 'static>(mut self, store: S) -> Self {
        self.database = Some(DatabaseProbe::new(store));
        self
    }

    /// Handle to toggle readiness from the process lifecycle.
    #[must_use]
    pub fn readiness(&self) -> Readiness {
        self.readiness.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readiness_starts_false_and_is_shared_between_clones() {
        let state = AppState::new("0.0.0", RoleSet::all());
        let handle = state.readiness();
        assert!(!state.readiness.is_ready());
        handle.set(true);
        assert!(state.readiness.is_ready());
        handle.set(false);
        assert!(!state.readiness.is_ready());
    }
}
