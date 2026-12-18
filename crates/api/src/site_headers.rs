//! Security headers for business site responses.

use axum::Router;
use axum::http::{HeaderName, HeaderValue};
use axum::middleware::map_response;
use axum::response::Response;
use tempro_sites::SECURITY_HEADERS;

/// Adds the business site security headers (strict Content-Security-Policy,
/// `nosniff`, referrer and framing policies) to every response of `router`,
/// replacing any value a handler may have set.
///
/// Apply it to the routes that serve business sites, not to the API.
pub fn with_site_security_headers<S>(router: Router<S>) -> Router<S>
where
    S: Clone + Send + Sync + 'static,
{
    router.layer(map_response(set_site_security_headers))
}

async fn set_site_security_headers(mut response: Response) -> Response {
    let headers = response.headers_mut();
    for (name, value) in SECURITY_HEADERS {
        headers.insert(
            HeaderName::from_static(name),
            HeaderValue::from_static(value),
        );
    }
    response
}

#[cfg(test)]
mod tests {
    use axum::Router;
    use axum::body::Body;
    use axum::http::{Request, StatusCode, header};
    use axum::response::{Html, IntoResponse};
    use axum::routing::get;
    use tempro_sites::SECURITY_HEADERS;
    use tower::ServiceExt;

    use super::with_site_security_headers;

    async fn page() -> impl IntoResponse {
        (
            [(header::CONTENT_SECURITY_POLICY, "default-src *")],
            Html("<p>hi</p>"),
        )
    }

    #[tokio::test]
    async fn every_site_response_carries_the_security_headers() {
        let router: Router = with_site_security_headers(Router::new().route("/", get(page)));
        for uri in ["/", "/missing"] {
            let response = router
                .clone()
                .oneshot(
                    Request::get(uri)
                        .body(Body::empty())
                        .expect("valid request"),
                )
                .await
                .expect("router is infallible");
            if uri == "/" {
                assert_eq!(response.status(), StatusCode::OK);
            }
            for (name, value) in SECURITY_HEADERS {
                let values: Vec<_> = response.headers().get_all(name).iter().collect();
                assert_eq!(values, [value], "{uri}: {name}");
            }
        }
    }
}
