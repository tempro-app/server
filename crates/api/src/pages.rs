//! The public booking pages: `/b/{slug}` to book and `/b/{slug}/booking` to
//! manage a booking, with their scripts and styles under `/assets/`, and
//! `/b/{slug}/qr.svg`, a QR code of the first one.
//!
//! The first response shows the business; a script then books through the
//! public API (`/v1/businesses/{slug}`). The manage token is only in the
//! fragment of the address, which browsers never send.

mod assets;
mod headers;
mod qr;
mod text;
mod view;

use askama::Template;
use axum::Router;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::{Next, from_fn, from_fn_with_state, map_response_with_state};
use axum::response::{Html, IntoResponse as _, Response};
use axum::routing::get;
use tempro_core::Business;

use self::qr::QrImage;
use self::view::{BookPage, ErrorPage, ManagePage, Shop};
use crate::business::{BusinessApi, BusinessStore};
use crate::error::ApiError;
use crate::panics::contained;
use crate::protection::Protection;

type Slug = Result<Path<String>, PathRejection>;

pub(crate) fn routes<S: BusinessStore>(api: BusinessApi<S>) -> Router {
    let protection = api.protection().clone();
    let policy = headers::Policy::new(protection.site_key().is_some());
    let pages = Router::new()
        .route("/{slug}", get(book::<S>))
        .route("/{slug}/booking", get(manage::<S>))
        .route("/{slug}/qr.svg", get(qr_code::<S>))
        .fallback(missing)
        .method_not_allowed_fallback(wrong_method)
        .with_state(api)
        // They read the database like the API does.
        .layer(from_fn_with_state(protection, limit))
        .layer(from_fn(contain));
    Router::new()
        .nest("/b", pages)
        .route("/assets/{file}", get(assets::serve))
        .layer(map_response_with_state(policy, headers::secure))
}

async fn book<S: BusinessStore>(
    State(api): State<BusinessApi<S>>,
    slug: Slug,
    headers: HeaderMap,
) -> Response {
    match shop(&api, slug).await {
        Ok(shop) => page(&BookPage::new(shop)),
        Err(error) => error_page(error.status(), &headers),
    }
}

async fn manage<S: BusinessStore>(
    State(api): State<BusinessApi<S>>,
    slug: Slug,
    headers: HeaderMap,
) -> Response {
    match shop(&api, slug).await {
        Ok(shop) => page(&ManagePage::new(shop)),
        Err(error) => error_page(error.status(), &headers),
    }
}

async fn qr_code<S: BusinessStore>(
    State(api): State<BusinessApi<S>>,
    slug: Slug,
    headers: HeaderMap,
) -> Response {
    let Some(url) = api.public_url() else {
        return missing(headers).await;
    };
    let image = async {
        let slug = business(&api, slug).await?.settings.slug;
        let image = QrImage::new(url, &slug).map_err(|error| ApiError::internal(&error))?;
        let svg = image.render().map_err(|error| ApiError::internal(&error))?;
        Ok::<_, ApiError>((slug, svg))
    };
    match image.await {
        Ok((slug, svg)) => {
            let name = format!("inline; filename=\"{}-qr.svg\"", slug.as_str());
            let headers = [
                (header::CONTENT_TYPE, "image/svg+xml"),
                (header::CONTENT_DISPOSITION, &*name),
                (header::CACHE_CONTROL, "no-cache"),
            ];
            (headers, svg).into_response()
        }
        Err(error) => error_page(error.status(), &headers),
    }
}

async fn missing(headers: HeaderMap) -> Response {
    error_page(StatusCode::NOT_FOUND, &headers)
}

async fn wrong_method(headers: HeaderMap) -> Response {
    error_page(StatusCode::METHOD_NOT_ALLOWED, &headers)
}

async fn business<S: BusinessStore>(
    api: &BusinessApi<S>,
    slug: Slug,
) -> Result<Business, ApiError> {
    // Only fails for a segment that is not UTF-8, which is no slug.
    let Path(slug) = slug.map_err(|_| ApiError::BUSINESS_NOT_FOUND)?;
    api.business(&slug).await
}

async fn shop<S: BusinessStore>(api: &BusinessApi<S>, slug: Slug) -> Result<Shop, ApiError> {
    let business = business(api, slug).await?;
    let emails = api.sends_emails(&business);
    Shop::new(&business, emails, api.protection().site_key())
        .map_err(|error| ApiError::internal(&error))
}

/// Middleware: [`crate::protection::limit`] with a page for an answer.
async fn limit(State(protection): State<Protection>, request: Request, next: Next) -> Response {
    match protection.admit(&request) {
        Ok(_) => next.run(request).await,
        Err(seconds) => {
            let mut response = error_page(StatusCode::TOO_MANY_REQUESTS, request.headers());
            let headers = response.headers_mut();
            headers.insert(header::RETRY_AFTER, seconds.into());
            response
        }
    }
}

/// Middleware: [`crate::panics::contained`] with a page for an answer.
async fn contain(request: Request, next: Next) -> Response {
    let headers = request.headers().clone();
    contained(request, next)
        .await
        .unwrap_or_else(|error| error_page(error.status(), &headers))
}

fn page(template: &impl Template) -> Response {
    let mut response = match template.render() {
        Ok(html) => Html(html).into_response(),
        Err(error) => {
            tracing::error!(%error, "a page could not be rendered");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// No business is known here, so the visitor chooses the language.
fn error_page(status: StatusCode, headers: &HeaderMap) -> Response {
    let language = text::of_visitor(headers);
    let mut response = page(&ErrorPage::new(status, language));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(header::VARY, HeaderValue::from_static("accept-language"));
    response
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use http_body_util::BodyExt as _;
    use tower::ServiceExt as _;

    use super::*;

    #[tokio::test]
    async fn a_panic_is_a_page_and_reveals_nothing() {
        #[allow(clippy::panic)]
        async fn broken() -> StatusCode {
            panic!("secret")
        }
        let router: Router = Router::new()
            .route("/", get(broken))
            .layer(from_fn(contain));
        let request = Request::get("/").header("accept-language", "es");
        let request = request.body(Body::empty()).expect("request");
        let response = router.oneshot(request).await.expect("infallible");
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let body = response.into_body().collect().await.expect("body");
        let body = String::from_utf8(body.to_bytes().to_vec()).expect("UTF-8");
        assert!(body.contains("Algo ha fallado"), "{body}");
        assert!(!body.contains("secret"), "{body}");
    }
}
