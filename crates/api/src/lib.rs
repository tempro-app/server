//! HTTP adapter of tempro built on axum.
//!
//! Every process role exposes the operational probes (`/healthz`, `/readyz`);
//! the versioned API lives under `/v1`.

mod health;
mod meta;
mod role;
mod site_headers;
mod state;

use axum::Router;
use axum::routing::get;

pub use role::{Role, RoleParseError, RoleSet};
pub use site_headers::with_site_security_headers;
pub use state::{AppState, Readiness};

/// Builds the HTTP router for the given application state.
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(health::healthz))
        .route("/readyz", get(health::readyz))
        .route("/v1/meta", get(meta::meta))
        .with_state(state)
}

#[cfg(test)]
pub(crate) mod test_support {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    use crate::{AppState, RoleSet, router};

    pub(crate) fn state() -> AppState {
        AppState::new("1.2.3", RoleSet::all())
    }

    pub(crate) async fn get(state: AppState, uri: &str) -> (StatusCode, Vec<u8>) {
        let response = router(state)
            .oneshot(
                Request::get(uri)
                    .body(Body::empty())
                    .expect("valid request"),
            )
            .await
            .expect("router is infallible");
        let status = response.status();
        let body = response
            .into_body()
            .collect()
            .await
            .expect("body collects")
            .to_bytes()
            .to_vec();
        (status, body)
    }
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    use crate::test_support::{get, state};

    #[tokio::test]
    async fn unknown_routes_return_404() {
        let (status, _) = get(state(), "/nope").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
}
