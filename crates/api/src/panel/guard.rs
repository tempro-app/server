//! Protection against requests that another site makes with the cookies of a
//! member.
//!
//! Three layers, each enough on its own in a current browser: the cookies are
//! `SameSite=Strict`; the browser has to say that the request comes from a page
//! of this server; and the body has to be declared as JSON, which another site
//! cannot do without a permission (CORS) that this server never gives.

use axum::extract::{Request, State};
use axum::http::header::{CONTENT_TYPE, HOST, ORIGIN};
use axum::http::{HeaderMap, Method};
use axum::middleware::Next;
use axum::response::{IntoResponse as _, Response};

use crate::error::ApiError;
use crate::public_url::PublicUrl;

#[derive(Debug, Clone)]
pub(super) struct Guard {
    public_url: Option<PublicUrl>,
}

impl Guard {
    pub(super) const fn new(public_url: Option<PublicUrl>) -> Self {
        Self { public_url }
    }

    fn admit(&self, method: &Method, headers: &HeaderMap) -> Result<(), ApiError> {
        if matches!(*method, Method::GET | Method::HEAD) {
            return Ok(());
        }
        if !self.is_own_page(headers) {
            return Err(ApiError::CROSS_SITE_REQUEST);
        }
        if !is_json(headers) {
            return Err(ApiError::UNSUPPORTED_MEDIA_TYPE);
        }
        Ok(())
    }

    /// `Sec-Fetch-Site` decides when it is there: no page can change it, and it
    /// is right behind any proxy. Browsers leave it out on plain HTTP, and old
    /// ones always; those send `Origin`. A request with neither does not come
    /// from a browser that can be trusted with a cookie.
    fn is_own_page(&self, headers: &HeaderMap) -> bool {
        if let Some(site) = headers.get("sec-fetch-site") {
            return site == "same-origin";
        }
        let text = |name| headers.get(name).and_then(|value| value.to_str().ok());
        let Some(origin) = text(ORIGIN) else {
            return false;
        };
        match (&self.public_url, text(HOST)) {
            (Some(url), _) => origin == url.origin(),
            (None, Some(host)) => {
                let authority = origin.split_once("://").map(|(_, authority)| authority);
                authority.is_some_and(|authority| authority.eq_ignore_ascii_case(host))
            }
            (None, None) => false,
        }
    }
}

fn is_json(headers: &HeaderMap) -> bool {
    let kind = headers.get(CONTENT_TYPE).and_then(|v| v.to_str().ok());
    let essence = kind.and_then(|kind| kind.split(';').next());
    essence.is_some_and(|kind| kind.trim().eq_ignore_ascii_case("application/json"))
}

/// Middleware: nothing that changes something gets past without the checks.
pub(super) async fn check(State(guard): State<Guard>, request: Request, next: Next) -> Response {
    match guard.admit(request.method(), request.headers()) {
        Ok(()) => next.run(request).await,
        Err(error) => error.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderName;

    use super::*;

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let pairs = pairs.iter().map(|(name, value)| {
            let value = value.parse().expect("value");
            (HeaderName::from_static(name), value)
        });
        pairs.collect()
    }

    fn guard(url: Option<&str>) -> Guard {
        Guard::new(url.map(|url| PublicUrl::parse(url).expect("url")))
    }

    const SITE: &str = "sec-fetch-site";
    const OWN: &str = "https://book.example";

    #[test]
    fn only_a_page_of_this_server_may_ask_for_changes() {
        for (url, sent, own) in [
            (Some(OWN), &[(SITE, "same-origin")][..], true),
            // As through the proxy of a development server.
            (
                Some(OWN),
                &[(SITE, "same-origin"), ("origin", "http://localhost:5173")],
                true,
            ),
            (Some(OWN), &[(SITE, "same-site"), ("origin", OWN)], false),
            (Some(OWN), &[(SITE, "cross-site"), ("origin", OWN)], false),
            (Some(OWN), &[(SITE, "none")], false),
            (Some(OWN), &[("origin", OWN)], true),
            (Some("https://book.example:443"), &[("origin", OWN)], true),
            (Some(OWN), &[("origin", "http://book.example")], false),
            (
                Some(OWN),
                &[("origin", "https://book.example.evil.example")],
                false,
            ),
            (
                Some(OWN),
                &[("origin", "https://evil.example"), ("host", "evil.example")],
                false,
            ),
            (Some(OWN), &[("origin", "null")], false),
            (Some(OWN), &[], false),
            (
                None,
                &[
                    ("origin", "http://10.0.0.5:8080"),
                    ("host", "10.0.0.5:8080"),
                ],
                true,
            ),
            (
                None,
                &[("origin", "http://evil.example"), ("host", "10.0.0.5:8080")],
                false,
            ),
            (None, &[("origin", "null"), ("host", "null")], false),
            (None, &[("origin", OWN)], false),
        ] {
            assert_eq!(guard(url).is_own_page(&headers(sent)), own, "{sent:?}");
        }
    }

    #[test]
    fn what_a_form_can_send_is_not_json() {
        for (kind, json) in [
            ("application/json", true),
            ("Application/JSON; charset=utf-8", true),
            ("text/plain", false),
            ("text/plain; application/json", false),
            ("application/x-www-form-urlencoded", false),
            ("application/jsonp", false),
        ] {
            assert_eq!(is_json(&headers(&[("content-type", kind)])), json, "{kind}");
        }
        assert!(!is_json(&headers(&[])));
    }

    #[test]
    fn reading_needs_nothing_and_every_other_method_does() {
        let guard = guard(Some(OWN));
        assert!(guard.admit(&Method::GET, &headers(&[])).is_ok());
        for method in [Method::POST, Method::PUT, Method::PATCH, Method::DELETE] {
            assert!(guard.admit(&method, &headers(&[])).is_err(), "{method}");
        }
    }
}
