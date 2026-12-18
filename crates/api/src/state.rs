//! Shared application state injected into handlers.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::role::RoleSet;

/// Whether the process accepts new traffic (served by `/readyz`).
///
/// The process lifecycle sets it once the listener is bound and clears it as
/// soon as a graceful shutdown begins. It does not check dependencies yet:
/// database reachability will be added together with the storage layer.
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

/// State shared by every request handler.
#[derive(Debug, Clone)]
pub struct AppState {
    pub(crate) version: &'static str,
    pub(crate) roles: RoleSet,
    pub(crate) readiness: Readiness,
}

impl AppState {
    /// Creates the state for a process running `roles`, starting not ready.
    #[must_use]
    pub fn new(version: &'static str, roles: RoleSet) -> Self {
        Self {
            version,
            roles,
            readiness: Readiness::default(),
        }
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
