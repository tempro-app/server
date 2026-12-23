//! HTTP adapter of tempro built on axum.
//!
//! Every process role exposes the operational probes (`/healthz`, `/readyz`);
//! the versioned API lives under `/v1`. The public booking endpoints and the
//! HTML pages over them ([`router_with_business`]) are mounted only by the
//! `api` role, and so is the API of the panel ([`router_with_panel`]). Every error is JSON in one shape (see `api/openapi.yaml`),
//! except under `/b/`, where it is a page.

mod business;
mod client;
mod error;
mod health;
mod meta;
mod pages;
mod panel;
mod panics;
mod protection;
mod public_url;
mod random;
mod rate_limit;
mod role;
mod site_headers;
mod state;

use axum::Router;
use axum::middleware::from_fn;
use axum::routing::get;

pub use business::{BusinessApi, BusinessStore};
pub use client::{InvalidProxy, TrustedProxies};
pub use panel::{PanelApi, PanelStore};
pub use protection::{InvalidSiteKey, Protection, SiteKey};
pub use public_url::{InvalidPublicUrl, PublicUrl};
pub use rate_limit::{InvalidRateLimit, RateLimit};
pub use role::{Role, RoleParseError, RoleSet};
pub use site_headers::with_site_security_headers;
pub use state::{AppState, Readiness};

/// Builds the HTTP router with the endpoints every role serves.
pub fn router(state: AppState) -> Router {
    finish(common(state))
}

/// Like [`router`], plus the public booking endpoints and pages when the
/// process runs the `api` role. `/readyz` also checks the database of `api`.
pub fn router_with_business<S: BusinessStore>(state: AppState, api: BusinessApi<S>) -> Router {
    finish(with_business(state, api))
}

/// Like [`router_with_business`], plus the API of the panel in the same role.
pub fn router_with_panel<S: BusinessStore, P: PanelStore>(
    state: AppState,
    api: BusinessApi<S>,
    panel: PanelApi<P>,
) -> Router {
    let mount = state.roles.contains(Role::Api);
    let mut router = with_business(state, api);
    if mount {
        router = router.merge(panel::routes(panel));
    }
    finish(router)
}

fn with_business<S: BusinessStore>(state: AppState, api: BusinessApi<S>) -> Router {
    let mount = state.roles.contains(Role::Api);
    let router = common(state.with_database(api.store().clone()));
    if !mount {
        return router;
    }
    router
        .merge(pages::routes(api.clone()))
        .merge(business::routes(api))
}

/// What no route answers, and a panic of any of them.
fn finish(router: Router) -> Router {
    router
        .fallback(async || error::ApiError::NOT_FOUND)
        .method_not_allowed_fallback(async || error::ApiError::METHOD_NOT_ALLOWED)
        .layer(from_fn(panics::contain))
}

fn common(state: AppState) -> Router {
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
        let (status, body) = get(state(), "/nope").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let body: serde_json::Value = serde_json::from_slice(&body).expect("JSON");
        assert_eq!(body["error"]["code"], "not_found");
    }
}
