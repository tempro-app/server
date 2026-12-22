//! Liveness and readiness probes used by Docker and Kubernetes.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use serde::Serialize;

use crate::state::AppState;

#[derive(Debug, Serialize)]
pub(crate) struct Probe {
    status: &'static str,
}

/// Liveness: the process is running and the HTTP stack answers.
pub(crate) async fn healthz() -> Json<Probe> {
    Json(Probe { status: "ok" })
}

/// Readiness: the process accepts new traffic. It is unavailable while the
/// process starts, while its database does not answer, and again as soon as a
/// graceful shutdown begins, so load balancers stop routing to it before
/// connections are drained.
pub(crate) async fn readyz(State(state): State<AppState>) -> (StatusCode, Json<Probe>) {
    let database_is_up = async {
        match &state.database {
            Some(database) => database.is_up().await,
            None => true,
        }
    };
    if state.readiness.is_ready() && database_is_up.await {
        (StatusCode::OK, Json(Probe { status: "ready" }))
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(Probe {
                status: "not_ready",
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;
    use serde_json::{Value, json};

    use tempro_core::{StorageError, StorageHealth};

    use crate::state::DATABASE_TIMEOUT;
    use crate::test_support::{get, state};

    fn json(body: &[u8]) -> Value {
        serde_json::from_slice(body).expect("valid JSON body")
    }

    #[tokio::test]
    async fn healthz_is_always_ok() {
        let (status, body) = get(state(), "/healthz").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&body), json!({ "status": "ok" }));
    }

    #[tokio::test]
    async fn readyz_is_unavailable_until_marked_ready() {
        let (status, body) = get(state(), "/readyz").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(json(&body), json!({ "status": "not_ready" }));
    }

    #[tokio::test]
    async fn readyz_is_unavailable_again_once_shutdown_begins() {
        let state = state();
        state.readiness().set(true);
        state.readiness().set(false);
        let (status, body) = get(state, "/readyz").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(json(&body), json!({ "status": "not_ready" }));
    }

    /// A database that answers, fails or hangs.
    #[derive(Clone)]
    enum Database {
        Up,
        Down,
        Hung,
    }

    impl StorageHealth for Database {
        async fn ping(&self) -> Result<(), StorageError> {
            match self {
                Self::Up => Ok(()),
                Self::Down => Err(StorageError::Backend("refused".to_owned())),
                Self::Hung => std::future::pending().await,
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn readyz_follows_the_database() {
        for (database, expected) in [
            (Database::Up, StatusCode::OK),
            (Database::Down, StatusCode::SERVICE_UNAVAILABLE),
            (Database::Hung, StatusCode::SERVICE_UNAVAILABLE),
        ] {
            let state = state().with_database(database);
            state.readiness().set(true);
            let started = tokio::time::Instant::now();
            assert_eq!(get(state, "/readyz").await.0, expected);
            assert!(started.elapsed() <= DATABASE_TIMEOUT);
        }
    }

    #[tokio::test]
    async fn readyz_is_ok_once_ready() {
        let state = state();
        state.readiness().set(true);
        let (status, body) = get(state, "/readyz").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&body), json!({ "status": "ready" }));
    }
}
