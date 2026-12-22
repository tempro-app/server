//! The QR code of the booking page. It is read back from the image itself.

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use rqrr::PreparedImage;
use tempro_api::{Protection, PublicUrl, RateLimit, TrustedProxies};
use tempro_core::BusinessConfigStore as _;

use super::common::support::business::settings;
use super::common::support::{SqliteEnv, fixture, sqlite};
use super::common::{Api, router_public, unlimited};
use super::pages::{Page, book_path, fetch, open, open_in, read_as, shop};

const PUBLIC: &str = "https://book.example";

fn public(env: &SqliteEnv, url: &str) -> Router {
    let url = PublicUrl::parse(url).expect("address");
    router_public(env.store.clone(), unlimited(), url).0
}

fn qr_path(api: &Api) -> String {
    format!("{}/qr.svg", book_path(api))
}

fn between<'a>(text: &'a str, start: &str, end: &str) -> &'a str {
    let (_, rest) = text.split_once(start).expect(start);
    rest.split_once(end).expect(end).0
}

/// The dark modules that the path of the image draws, row by row.
fn drawn(svg: &str) -> Vec<Vec<bool>> {
    let side = between(svg, r#"viewBox="0 0 "#, "\"");
    let (width, height) = side.split_once(' ').expect("two sides");
    assert_eq!(width, height);
    let side: usize = width.parse().expect("modules");
    let mut modules = vec![vec![false; side]; side];
    assert_eq!(svg.matches("<path").count(), 1);
    let path = between(svg, r#" d="M"#, "z\"");
    for bar in path.split("zM") {
        let (x, rest) = bar.split_once(' ').expect("x");
        let (y, rest) = rest.split_once('h').expect("y");
        let (length, rest) = rest.split_once("v1h-").expect("length");
        assert_eq!(length, rest, "a closed bar");
        let [x, y, length] = [x, y, length].map(|n| n.parse::<usize>().expect("number"));
        modules[y][x..x + length].fill(true);
    }
    modules
}

/// What a phone reads: the text and the level of error correction.
fn read(svg: &str) -> (String, u16) {
    const PIXELS: usize = 6;
    let modules = drawn(svg);
    let side = modules.len() * PIXELS;
    let mut image = PreparedImage::prepare_from_greyscale(side, side, |x, y| {
        if modules[y / PIXELS][x / PIXELS] {
            0
        } else {
            255
        }
    });
    let codes = image.detect_grids();
    assert_eq!(codes.len(), 1);
    let (meta, text) = codes[0].decode().expect("a readable code");
    (text, meta.ecc_level)
}

fn assert_image(page: &Page) {
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert_eq!(page.header("content-type"), "image/svg+xml");
}

#[tokio::test]
async fn the_code_opens_the_booking_page_at_the_configured_address() {
    /// Quartile, as the format information of a code writes it.
    const QUARTILE: u16 = 3;
    let env = sqlite().await;
    let longest_host = format!(
        "https://{}.{}.example:65535",
        "h".repeat(63),
        "o".repeat(63)
    );
    for slug in ["abc", &"s".repeat(63)] {
        // The slug of a business never changes, so each one is of another.
        let tenant = fixture(&env.store, 0).await.tenant;
        let saved = env.store.save_settings(tenant, settings(slug)).await;
        saved.expect("settings");
        for (configured, base) in [
            (PUBLIC, PUBLIC),
            ("https://book.example/", PUBLIC),
            ("http://localhost:8080", "http://localhost:8080"),
            ("http://192.168.1.20:8080", "http://192.168.1.20:8080"),
            (&*longest_host, &*longest_host),
        ] {
            let router = public(&env, configured);
            // What the request says about the address must not matter.
            let request = Request::get(format!("/b/{slug}/qr.svg"))
                .header("host", "evil.example")
                .header("x-forwarded-host", "evil.example")
                .header("x-forwarded-proto", "ftp")
                .body(Body::empty());
            let page = fetch(&router, request.expect("request")).await;
            assert_image(&page);
            let expected = (format!("{base}/b/{slug}?src=qr"), QUARTILE);
            assert_eq!(read(&page.body), expected);
        }
    }
}

#[tokio::test]
async fn the_image_is_ready_to_print() {
    let (api, env) = shop().await;
    let page = open(&public(&env, PUBLIC), &qr_path(&api)).await;
    assert_image(&page);
    assert!(page.body.starts_with("<svg "), "{}", page.body);
    page.has(r#"xmlns="http://www.w3.org/2000/svg""#);
    page.has(r#" width="1024" height="1024""#);
    page.has(r#" shape-rendering="crispEdges""#);
    page.has(r##"<rect width="100%" height="100%" fill="#fff"/>"##);
    page.has(r##"<path fill="#000""##);
    let title = format!("<title>{PUBLIC}{}?src=qr</title>", book_path(&api));
    page.has(&title);
    // The policy of the pages would block them.
    assert!(!page.body.contains("style") && !page.body.contains("<script"));

    // The quiet zone is four modules on every side, no more and no less.
    let modules = drawn(&page.body);
    let end = modules.len() - 4;
    let dark = |x: usize, y: usize| modules[y][x];
    for i in 0..modules.len() {
        for edge in (0..4).chain(end..modules.len()) {
            assert!(!dark(i, edge) && !dark(edge, i), "{i} {edge}");
        }
    }
    assert!(dark(4, 4) && dark(end - 1, 4) && dark(4, end - 1));
}

#[tokio::test]
async fn the_image_has_a_name_and_the_headers_of_the_pages() {
    let (api, env) = shop().await;
    let router = public(&env, PUBLIC);
    let image = open(&router, &qr_path(&api)).await;
    assert_image(&image);
    let slug = api.business.settings.slug.as_str();
    let name = format!(r#"inline; filename="{slug}-qr.svg""#);
    assert_eq!(image.header("content-disposition"), name);
    assert_eq!(image.header("cache-control"), "no-cache");
    let page = open(&router, &book_path(&api)).await;
    for name in [
        "content-security-policy",
        "x-content-type-options",
        "x-frame-options",
        "referrer-policy",
        "permissions-policy",
        "cross-origin-opener-policy",
        "cross-origin-resource-policy",
    ] {
        assert_eq!(image.header(name), page.header(name), "{name}");
    }
}

#[tokio::test]
async fn it_answers_head_and_refuses_other_methods() {
    let (api, env) = shop().await;
    let router = public(&env, PUBLIC);
    let request = |method| Request::builder().method(method).uri(qr_path(&api));
    let head = request("HEAD").body(Body::empty()).expect("request");
    let head = fetch(&router, head).await;
    assert_image(&head);
    assert_eq!(head.body, "");
    let post = request("POST").body(Body::empty()).expect("request");
    let post = fetch(&router, post).await;
    assert_eq!(post.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(post.header("content-type"), "text/html; charset=utf-8");
}

#[tokio::test]
async fn without_an_address_or_a_business_there_is_only_the_page_not_found() {
    let (api, env) = shop().await;
    let router = public(&env, PUBLIC);
    assert_image(&open(&router, &qr_path(&api)).await);
    for (router, path) in [
        (&api.router, &*qr_path(&api)),
        (&router, "/b/nobody/qr.svg"),
        (&router, "/b/NOT_A_SLUG/qr.svg"),
        (&router, "/b/%FF/qr.svg"),
    ] {
        let page = open_in(router, path, "es").await;
        let unknown = open_in(router, "/b/a/b/c", "es").await;
        assert_eq!(page.status, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(page.headers, unknown.headers, "{path}");
        assert_eq!(page.body, unknown.body, "{path}");
    }
}

#[tokio::test]
async fn it_spends_the_allowance_for_reading() {
    let (api, env) = shop().await;
    let limit = RateLimit::new(2, 1).expect("limit");
    let protection = Protection::new(limit, limit, TrustedProxies::default());
    let url = PublicUrl::parse(PUBLIC).expect("address");
    let (router, _) = router_public(env.store.clone(), protection, url);
    assert_eq!(
        read_as(&router, &book_path(&api)).await.status,
        StatusCode::OK
    );
    assert_image(&read_as(&router, &qr_path(&api)).await);
    let refused = read_as(&router, &qr_path(&api)).await;
    assert_eq!(refused.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(refused.header("content-type"), "text/html; charset=utf-8");
}

#[tokio::test]
async fn the_page_is_the_same_when_it_is_opened_from_the_code() {
    let (api, _env) = shop().await;
    let path = book_path(&api);
    let page = open(&api.router, &path).await;
    let scanned = open(&api.router, &format!("{path}?src=qr")).await;
    assert_eq!(scanned.status, StatusCode::OK);
    assert_eq!(scanned.body, page.body);
}
