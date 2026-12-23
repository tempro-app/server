//! The HTML booking pages: what they show, their headers and their assets.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use http_body_util::BodyExt as _;
use serde_json::Value;
use tempro_api::{Protection, RateLimit, RoleSet, TrustedProxies};
use tempro_core::{BusinessConfigStore as _, Currency, DisplayName, EmailPreferences, Locale};
use tower::ServiceExt as _;

use super::common::support::business::professional;
use super::common::support::{SqliteEnv, sqlite};
use super::common::{
    Api, Counter, FakeVerifier, router_protected, router_with_emails, site_key, unlimited,
};

const SITE_KEY: &str = "1x00000000000000000000AA";
const CLOUDFLARE: &str = "https://challenges.cloudflare.com";

pub(super) struct Page {
    pub(super) status: StatusCode,
    pub(super) headers: HeaderMap,
    pub(super) body: String,
}

impl Page {
    pub(super) fn header(&self, name: &str) -> &str {
        let values: Vec<_> = self.headers.get_all(name).iter().collect();
        assert_eq!(values.len(), 1, "{name}: {values:?}");
        values[0].to_str().expect("text")
    }

    /// The data for the script of the page.
    fn data(&self) -> Value {
        let block = r#"<script type="application/json" id="data">"#;
        let (_, rest) = self.body.split_once(block).expect("data");
        let (json, _) = rest.split_once("</script>").expect("end of data");
        serde_json::from_str(json).expect("JSON")
    }

    #[track_caller]
    pub(super) fn has(&self, text: &str) {
        assert!(self.body.contains(text), "{text:?} is not in {}", self.body);
    }
}

pub(super) async fn fetch(router: &Router, request: Request<Body>) -> Page {
    let response = router.clone().oneshot(request).await.expect("infallible");
    let (parts, body) = response.into_parts();
    let bytes = body.collect().await.expect("body").to_bytes();
    Page {
        status: parts.status,
        headers: parts.headers,
        body: String::from_utf8(bytes.to_vec()).expect("UTF-8"),
    }
}

pub(super) async fn open_in(router: &Router, path: &str, languages: &str) -> Page {
    let request = Request::get(path)
        .header(header::ACCEPT_LANGUAGE, languages)
        .body(Body::empty());
    fetch(router, request.expect("request")).await
}

pub(super) async fn open(router: &Router, path: &str) -> Page {
    open_in(router, path, "").await
}

pub(super) async fn shop() -> (Api, SqliteEnv) {
    let env = sqlite().await;
    (Api::new(env.store.clone(), 1).await, env)
}

pub(super) fn book_path(api: &Api) -> String {
    format!("/b/{}", api.business.settings.slug.as_str())
}

fn manage_path(api: &Api) -> String {
    format!("{}/booking", book_path(api))
}

/// Saves the settings of the business with another language and currency.
async fn talk(api: &Api, env: &SqliteEnv, locale: &str, currency: &str) {
    let mut settings = api.business.settings.clone();
    settings.locale = Locale::new(locale).expect("locale");
    settings.currency = Currency::new(currency).expect("currency");
    let tenant = api.business.fixture.tenant;
    let saved = env.store.save_settings(tenant, settings).await;
    saved.expect("settings");
}

fn guarded(env: &SqliteEnv) -> Router {
    let protection = unlimited().with_verifier(Arc::new(FakeVerifier::default()), site_key());
    router_protected(env.store.clone(), protection).0
}

/// An address is only asked for where some email can be sent. Without it the
/// script finds an element whose value is always empty in its place.
#[tokio::test]
async fn the_address_is_asked_for_when_there_is_a_use_for_it() {
    let asked = |page: &Page| {
        let field = page.body.contains(r#"type="email""#);
        assert_eq!(page.body.contains("Correo electrónico"), field);
        let nothing = r#"<select id="email" hidden></select>"#;
        assert_ne!(page.body.contains(nothing), field);
        assert_eq!(page.body.matches(r#"id="email""#).count(), 1);
        assert_eq!(page.body.matches(r#"id="email-error""#).count(), 1);
        field
    };
    let (api, env) = shop().await;
    let entropy = Arc::new(Counter(AtomicU64::default()));
    let (sending, _) = router_with_emails(env.store.clone(), entropy);
    let path = book_path(&api);
    // The business wants them all, but this server sends none.
    assert!(!asked(&open(&api.router, &path).await));
    assert!(asked(&open(&sending, &path).await));

    let off = EmailPreferences::default();
    api.business.choose(&env.store, off).await;
    assert!(!asked(&open(&sending, &path).await));
    let only_one = EmailPreferences {
        cancelled: true,
        ..off
    };
    api.business.choose(&env.store, only_one).await;
    assert!(asked(&open(&sending, &path).await));
}

#[tokio::test]
async fn the_first_response_already_shows_the_business() {
    let (api, _env) = shop().await;
    let page = open(&api.router, &book_path(&api)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(page.header("content-type"), "text/html; charset=utf-8");
    page.has(r#"<html lang="es">"#);
    page.has("<title>Reserva cita en Test barber</title>");
    page.has(r#"<meta property="og:title" content="Reserva cita en Test barber">"#);
    page.has(r#"<meta name="description" content="#);
    page.has("Haircut");
    page.has("30 min");
    page.has("15,00\u{a0}€");
    page.has("Marta");
    page.has("<noscript>");
    assert!(!page.body.contains("noindex"));

    let data = page.data();
    assert_eq!(data["name"], "Test barber");
    assert_eq!(data["time_zone"], "UTC");
    assert_eq!(data["language"], "es");
    assert_eq!(data["format_locale"], "es-ES");
    assert_eq!(data["calling_code"], "34");
    assert_eq!(data["site_key"], Value::Null);
    let service = api.business.service.id.as_uuid().to_string();
    assert_eq!(data["services"][0]["id"], service);
    assert_eq!(data["staff"][0]["service_ids"][0], service);
    assert!(data["text"]["service_gone"].is_string());
}

#[tokio::test]
async fn the_page_of_a_booking_is_not_indexed_and_knows_no_token() {
    let (api, _env) = shop().await;
    let page = open(&api.router, &manage_path(&api)).await;
    assert_eq!(page.status, StatusCode::OK);
    page.has(r#"<meta name="robots" content="noindex">"#);
    page.has("<title>Tu cita en Test barber</title>");
    assert_eq!(page.data()["name"], "Test barber");
}

#[tokio::test]
async fn any_other_language_is_english_and_prices_follow_the_currency() {
    let (api, env) = shop().await;
    for (locale, currency, lang, format, code, price) in [
        ("en-US", "USD", "en", "en-US", "1", "$15.00"),
        ("en-GB", "GBP", "en", "en-GB", "44", "£15.00"),
        ("fr-FR", "EUR", "en", "en-FR", "33", "€15.00"),
        ("ja-JP", "JPY", "en", "en-JP", "81", "¥1,500"),
        ("ar-KW", "KWD", "en", "en-KW", "965", "KWD\u{a0}1.500"),
        ("es-CL", "CLP", "es", "es-CL", "56", "$1.500"),
        ("es", "EUR", "es", "es", "", "15,00\u{a0}€"),
        ("en-1", "EUR", "en", "en", "", "€15.00"),
    ] {
        talk(&api, &env, locale, currency).await;
        let page = open(&api.router, &book_path(&api)).await;
        page.has(&format!(r#"<html lang="{lang}">"#));
        page.has(&format!(">{price}<"));
        let data = page.data();
        assert_eq!(data["format_locale"], format, "{locale}");
        assert_eq!(data["calling_code"].as_str().unwrap_or(""), code);
    }
    // The language of the business wins over the one of the visitor.
    talk(&api, &env, "en-US", "USD").await;
    let page = open_in(&api.router, &book_path(&api), "es-ES").await;
    page.has("<title>Book an appointment at Test barber</title>");
}

#[tokio::test]
async fn hostile_names_stay_text() {
    const NAME: &str = "</script><img src=x onerror=alert(1)>&\"'";
    let (api, env) = shop().await;
    let tenant = api.business.fixture.tenant;
    let name = || DisplayName::new(NAME).expect("name");
    let mut settings = api.business.settings.clone();
    settings.name = name();
    let mut service = api.business.service.clone();
    service.name = name();
    let staff = professional(api.business.fixture.id(0), NAME, &[service.id]);
    let store = &env.store;
    let saved = store.save_settings(tenant, settings).await;
    saved.expect("settings");
    store.save_service(tenant, service).await.expect("service");
    let saved = store.save_professional(tenant, staff).await;
    saved.expect("professional");

    for path in [book_path(&api), manage_path(&api)] {
        let page = open(&api.router, &path).await;
        assert_eq!(page.status, StatusCode::OK);
        assert!(!page.body.contains("<img"), "{}", page.body);
        page.has("&#60;/script&#62;");
        let data = page.data();
        for shown in [&data["name"], &data["services"][0]["name"]] {
            assert_eq!(shown, NAME);
        }
        let (_, block) = page.body.split_once(r#"id="data">"#).expect("data");
        let (block, _) = block.split_once("</script>").expect("end");
        for raw in ['<', '>', '&'] {
            assert!(!block.contains(raw), "{raw:?}");
        }
    }
}

#[tokio::test]
async fn services_nobody_performs_are_not_offered() {
    let (api, env) = shop().await;
    let f = &api.business.fixture;
    let idle = professional(f.id(0), "Marta", &[]);
    let saved = env.store.save_professional(f.tenant, idle).await;
    saved.expect("professional");
    let page = open(&api.router, &book_path(&api)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(!page.body.contains("data-service="), "{}", page.body);
    page.has("no admite reservas");
}

fn directive<'a>(page: &'a Page, name: &str) -> Option<&'a str> {
    let policy = page.header("content-security-policy");
    let mut directives = policy.split(';').map(str::trim);
    directives.find_map(|d| d.strip_prefix(name)?.strip_prefix(' '))
}

#[tokio::test]
async fn every_page_has_strict_headers() {
    let (api, _env) = shop().await;
    for path in [
        book_path(&api),
        manage_path(&api),
        "/b/nobody".to_owned(),
        "/b/nobody/at/all".to_owned(),
    ] {
        let page = open(&api.router, &path).await;
        for name in ["default-src", "base-uri", "form-action", "frame-ancestors"] {
            assert_eq!(directive(&page, name), Some("'none'"), "{name}");
        }
        for name in ["script-src", "style-src", "img-src", "connect-src"] {
            assert_eq!(directive(&page, name), Some("'self'"), "{name}");
        }
        assert_eq!(directive(&page, "frame-src"), None);
        assert_eq!(page.header("x-content-type-options"), "nosniff");
        assert_eq!(page.header("x-frame-options"), "DENY");
        let referrer = page.header("referrer-policy");
        assert_eq!(referrer, "strict-origin-when-cross-origin");
        assert!(page.header("permissions-policy").contains("camera=()"));
        assert_eq!(page.header("cache-control"), "no-store");
        // Nothing the policy would block.
        assert!(!page.body.contains("<style") && !page.body.contains(" style="));
        assert!(!page.body.contains(" onclick="));
        for script in page.body.split("<script").skip(1) {
            let external = script.starts_with(r#" type="module" src="/assets/"#);
            let data = script.starts_with(r#" type="application/json""#);
            assert!(external || data, "{script}");
        }
    }
}

#[tokio::test]
async fn cloudflare_is_allowed_only_with_turnstile() {
    let (api, env) = shop().await;
    let router = guarded(&env);
    let page = open(&router, &book_path(&api)).await;
    let scripts = format!("'self' {CLOUDFLARE}");
    assert_eq!(directive(&page, "script-src"), Some(&*scripts));
    assert_eq!(directive(&page, "frame-src"), Some(CLOUDFLARE));
    assert_eq!(directive(&page, "connect-src"), Some("'self'"));
    assert_eq!(page.data()["site_key"], SITE_KEY);
}

#[tokio::test]
async fn unknown_businesses_and_addresses_get_a_page_in_the_language_of_the_visitor() {
    let (api, _env) = shop().await;
    for path in [
        "/b/nobody",
        "/b/nobody/booking",
        "/b/NOT_A_SLUG",
        "/b/%FF",
        "/b/a/b/c",
    ] {
        for (languages, lang, title) in [
            ("es-MX,es;q=0.9,en;q=0.8", "es", "Página no encontrada"),
            ("fr;q=0.9, es;q=0.2, en;q=0.5", "en", "Page not found"),
            ("fr, es;q=0.5", "es", "Página no encontrada"),
            ("es;q=0, *", "en", "Page not found"),
            ("", "en", "Page not found"),
        ] {
            let page = open_in(&api.router, path, languages).await;
            assert_eq!(page.status, StatusCode::NOT_FOUND, "{path}");
            assert_eq!(page.header("content-type"), "text/html; charset=utf-8");
            page.has(&format!(r#"<html lang="{lang}">"#));
            page.has(title);
            assert_eq!(page.header("vary"), "accept-language");
        }
    }
}

#[tokio::test]
async fn a_wrong_method_gets_a_page_too() {
    let (api, _env) = shop().await;
    for path in [book_path(&api), manage_path(&api)] {
        let request = Request::post(&path).header("accept-language", "es");
        let page = fetch(&api.router, request.body(Body::empty()).expect("request")).await;
        assert_eq!(page.status, StatusCode::METHOD_NOT_ALLOWED, "{path}");
        assert_eq!(page.header("content-type"), "text/html; charset=utf-8");
        assert_eq!(page.header("allow"), "GET,HEAD");
        page.has(r#"<html lang="es">"#);
    }
}

#[tokio::test]
async fn a_failure_reveals_nothing() {
    let (api, env) = shop().await;
    env.store.close().await;
    let page = open_in(&api.router, &book_path(&api), "es").await;
    assert_eq!(page.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(page.header("content-type"), "text/html; charset=utf-8");
    assert_eq!(page.header("cache-control"), "no-store");
    page.has("Algo ha fallado");
    for internal in ["sql", "pool", "database", "internal_error"] {
        assert!(!page.body.to_lowercase().contains(internal), "{internal}");
    }
}

pub(super) async fn read_as(router: &Router, path: &str) -> Page {
    let mut request = Request::builder()
        .method(Method::GET)
        .uri(path)
        .body(Body::empty())
        .expect("request");
    let peer = SocketAddr::from(([203, 0, 113, 7], 4711));
    request.extensions_mut().insert(ConnectInfo(peer));
    fetch(router, request).await
}

#[tokio::test]
async fn pages_share_the_allowance_for_reading_and_assets_do_not() {
    let (api, env) = shop().await;
    let limit = RateLimit::new(3, 1).expect("limit");
    let protection = Protection::new(limit, limit, TrustedProxies::default());
    let (router, _) = router_protected(env.store.clone(), protection);
    let api_path = api.path("");
    for path in [&book_path(&api), &manage_path(&api), &api_path] {
        assert_eq!(read_as(&router, path).await.status, StatusCode::OK);
    }
    let page = read_as(&router, &book_path(&api)).await;
    assert_eq!(page.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(page.header("content-type"), "text/html; charset=utf-8");
    let wait: u64 = page.header("retry-after").parse().expect("seconds");
    assert!((1..=60).contains(&wait), "{wait}");
    page.has("Too many visits");
    assert_eq!(directive(&page, "default-src"), Some("'none'"));
    let refused = read_as(&router, &api_path).await;
    assert_eq!(refused.header("content-type"), "application/json");
    for _ in 0..10 {
        let asset = read_as(&router, "/assets/page.css").await;
        assert_eq!(asset.status, StatusCode::OK);
    }
}

#[tokio::test]
async fn only_the_api_role_serves_pages() {
    let (api, env) = shop().await;
    let entropy = Arc::new(super::common::Counter::default());
    let roles: RoleSet = "realtime,worker,hub".parse().expect("roles");
    let (router, _) = super::common::router_with(env.store.clone(), entropy, roles);
    for path in [&*book_path(&api), "/assets/page.css"] {
        let page = open(&router, path).await;
        assert_eq!(page.status, StatusCode::NOT_FOUND);
        assert_eq!(page.header("content-type"), "application/json");
    }
}

/// The addresses under `/assets/` that `text` names.
fn assets(text: &str) -> Vec<&str> {
    let found = text.split("\"/assets/").skip(1);
    found
        .map(|rest| rest.split('"').next().expect("end"))
        .collect()
}

#[tokio::test]
async fn assets_are_cached_for_ever_only_under_their_own_version() {
    let (api, _env) = shop().await;
    let mut seen = 0;
    for path in [book_path(&api), manage_path(&api)] {
        let page = open(&api.router, &path).await;
        for asset in assets(&page.body) {
            let (file, version) = asset.split_once("?v=").expect("a version");
            let current = open(&api.router, &format!("/assets/{asset}")).await;
            assert_eq!(current.status, StatusCode::OK, "{asset}");
            let caching = current.header("cache-control");
            assert_eq!(caching, "public, max-age=31536000, immutable");
            assert_eq!(current.header("x-content-type-options"), "nosniff");
            let kind = match file.rsplit_once('.').expect("extension").1 {
                "js" => "text/javascript; charset=utf-8",
                "css" => "text/css; charset=utf-8",
                _ => "image/svg+xml",
            };
            assert_eq!(current.header("content-type"), kind);
            // A page of another version of the server still gets something
            // that works, but nobody keeps it.
            for other in ["", "?v=", "?v=0123", &format!("?w={version}")] {
                let page = open(&api.router, &format!("/assets/{file}{other}")).await;
                assert_eq!(page.header("cache-control"), "no-cache", "{other}");
                assert_eq!(page.body, current.body);
            }
            // Modules import each other under the version too.
            for import in current.body.split("from './").skip(1) {
                let import = import.split('\'').next().expect("end");
                assert!(import.contains(".js?v="), "{file}: {import}");
                let module = open(&api.router, &format!("/assets/{import}")).await;
                assert_eq!(module.header("cache-control"), caching, "{import}");
                page.has(&format!(r#"rel="modulepreload" href="/assets/{import}""#));
            }
            seen += 1;
        }
    }
    assert!(seen > 6, "{seen}");
    for missing in ["/assets/nothing.js", "/assets/../Cargo.toml", "/assets/"] {
        let page = open(&api.router, missing).await;
        assert_eq!(page.status, StatusCode::NOT_FOUND, "{missing}");
    }
}
