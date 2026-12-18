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

/// Readiness: the process can serve traffic.
pub(crate) async fn readyz(State(state): State<AppState>) -> (StatusCode, Json<Probe>) {
    if state.readiness.is_ready() {
        (StatusCode::OK, Json(Probe { status: "ready" }))
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(Probe { status: "starting" }),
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
        assert_eq!(json(&body), json!({ "status": "starting" }));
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
