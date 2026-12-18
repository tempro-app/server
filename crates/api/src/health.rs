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
/// process starts and again as soon as a graceful shutdown begins, so load
/// balancers stop routing to it before connections are drained.
pub(crate) async fn readyz(State(state): State<AppState>) -> (StatusCode, Json<Probe>) {
    if state.readiness.is_ready() {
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

    #[tokio::test]
    async fn readyz_is_ok_once_ready() {
        let state = state();
        state.readiness().set(true);
        let (status, body) = get(state, "/readyz").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&body), json!({ "status": "ready" }));
    }
}
