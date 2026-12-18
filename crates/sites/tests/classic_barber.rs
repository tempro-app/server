//! The real `classic-barber` template (copied into `tests/fixtures`) renders
//! through the sandbox and keeps its structure.

// Test helpers outside #[test] functions may panic on broken fixtures.
#![allow(clippy::expect_used)]

mod support;

use std::path::Path;

use serde_json::{Value, json};
use support::{assert_safe, attribute_values};
use tempro_sites::{PageHead, SiteRenderer, TemplateSet};

fn fixture() -> TemplateSet {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/classic-barber");
    let mut set = TemplateSet::new();
    for dir in ["layouts", "sections"] {
        let mut entries: Vec<_> = std::fs::read_dir(root.join(dir))
            .expect("fixture dir")
            .map(|entry| entry.expect("entry").path())
            .collect();
        entries.sort();
        for path in entries {
            let file = path
                .file_name()
                .and_then(|n| n.to_str())
                .expect("utf-8 name");
            let source = std::fs::read_to_string(&path).expect("fixture file");
            set.insert(format!("{dir}/{file}"), source)
                .expect("valid name");
        }
    }
    set
}

fn sample_context() -> Value {
    json!({
        "locale": "es-ES",
        "business": {
            "name": "Sol & Co Barbers",
            "phone": "+34 600 123 456",
            "email": "hola@sol.example",
            "map_url": "https://maps.example.com/?q=Sol&z=17",
            "address": {
                "street": "Calle Mayor 1",
                "postal_code": "28013",
                "city": "Madrid",
                "region": "Madrid",
                "country": "ES"
            }
        },
        "services": [
            { "name": "Haircut", "description": "Classic cut", "duration_min": 30, "price": "15,00 €", "price_from": false },
            { "name": "Beard", "description": null, "duration_min": 20, "price": "10,00 €", "price_from": true }
        ],
        "team": [
            { "name": "Ana", "role": "Barber", "bio": "Fades.", "photo_url": "/media/team/ana.jpg" },
            { "name": "Luis", "role": null, "bio": null, "photo_url": null }
        ],
        "hours": [
            { "day": "Monday", "closed": false, "intervals": [ { "start": "09:00", "end": "14:00" }, { "start": "16:00", "end": "20:00" } ] },
            { "day": "Sunday", "closed": true, "intervals": [] }
        ],
        "page": { "sections": [
            { "id": "hero", "variant": "left" },
            { "id": "services", "variant": null },
            { "id": "team", "variant": null },
            { "id": "location", "variant": null },
            { "id": "hours", "variant": null }
        ] },
        "options": {
            "accent_color": "#b08d57",
            "background_color": "#141414",
            "heading_font": "serif",
            "show_prices": true,
            "tagline": "Classic cuts, sharp fades."
        },
        "urls": {
            "home": "/",
            "booking": "/book",
            "stylesheet": "/sites/classic-barber/style.css",
            "legal_notice": "/legal",
            "privacy": "/privacy",
            "cookies": "/cookies"
        },
        "now_year": 2026
    })
}

fn head() -> PageHead {
    PageHead {
        lang: "es-ES".into(),
        title: "Sol & Co Barbers | Classic cuts, sharp fades.".into(),
        description: Some("Classic cuts, sharp fades.".into()),
        stylesheets: vec![
            "/sites/classic-barber/style.css".into(),
            "/sites/1/theme.css".into(),
        ],
        body_classes: vec!["font-serif".into()],
    }
}

#[test]
fn renders_with_expected_structure() {
    let renderer = SiteRenderer::new(fixture()).expect("fixture compiles");
    let body = renderer
        .render_body("layouts/base.html", &sample_context())
        .expect("fixture renders");
    assert_safe(&body);

    for fragment in [
        r#"<h1 id="hero-title">Sol &amp; Co Barbers</h1>"#,
        r#"<h2 id="services-title">Services</h2>"#,
        r#"<h2 id="team-title">Our team</h2>"#,
        r#"<h2 id="location-title">Find us</h2>"#,
        r#"<h2 id="hours-title">Opening hours</h2>"#,
        r#"<main id="main">"#,
        r#"<section class="hero hero--left" aria-labelledby="hero-title">"#,
        r#"<table class="hours__table">"#,
        r#"<th scope="row">Monday</th>"#,
        r#"src="/media/team/ana.jpg""#,
        r#"loading="lazy""#,
        "<address",
        "\u{a9} 2026 Sol &amp; Co Barbers",
        "from 10,00 €",
    ] {
        assert!(body.contains(fragment), "missing {fragment} in {body}");
    }
    assert_eq!(body.matches("<h1").count(), 1);

    let hrefs = attribute_values(&body, "href");
    for expected in [
        "#main",
        "/",
        "/book",
        "tel:+34600123456",
        "mailto:hola@sol.example",
        "https://maps.example.com/?q=Sol&z=17",
        "/legal",
        "/privacy",
        "/cookies",
    ] {
        assert!(
            hrefs.iter().any(|href| href == expected),
            "missing href {expected} in {hrefs:?}"
        );
    }

    // The template's own <head> and inline style are dropped: the server
    // builds the head and serves theme values as a stylesheet.
    assert!(!body.contains("<title"));
    assert!(!body.contains("--accent"));
}

#[test]
fn renders_a_full_document_with_trusted_head() {
    let renderer = SiteRenderer::new(fixture()).expect("fixture compiles");
    let page = renderer
        .render_page("layouts/base.html", &sample_context(), &head())
        .expect("fixture renders");
    assert!(page.starts_with("<!doctype html>\n<html lang=\"es-ES\">\n<head>\n"));
    assert_eq!(page.matches("<title>").count(), 1);
    assert_eq!(page.matches("<body").count(), 1);
    assert!(page.contains("<title>Sol &amp; Co Barbers | Classic cuts, sharp fades.</title>"));
    assert!(page.contains(r#"<link rel="stylesheet" href="/sites/classic-barber/style.css">"#));
    assert!(page.contains(r#"<body class="font-serif">"#));
    assert!(page.ends_with("</body>\n</html>\n"));
}

#[test]
fn hostile_business_data_stays_inert() {
    let mut context = sample_context();
    let evil = "javascript:alert(1)";
    context["business"]["name"] = json!("<script>alert(1)</script>");
    context["business"]["map_url"] = json!(evil);
    context["business"]["email"] = json!("\"><script>alert(1)</script>");
    context["team"][0]["photo_url"] = json!(evil);
    context["team"][0]["name"] = json!("\" onerror=\"alert(1)");
    context["urls"]["booking"] = json!(evil);
    context["urls"]["home"] = json!("//evil.example/");
    context["options"]["tagline"] = json!("</p><img src=x onerror=alert(1)>");
    context["page"]["sections"][0]["variant"] = json!("x\" onmouseover=\"alert(1)");

    let renderer = SiteRenderer::new(fixture()).expect("fixture compiles");
    let body = renderer
        .render_body("layouts/base.html", &context)
        .expect("fixture renders");
    assert_safe(&body);
    assert!(body.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
}

#[test]
fn a_large_business_fits_in_the_default_limits() {
    let mut context = sample_context();
    let service = context["services"][0].clone();
    let member = context["team"][0].clone();
    context["services"] = Value::Array(vec![service; 300]);
    context["team"] = Value::Array(vec![member; 50]);
    let renderer = SiteRenderer::new(fixture()).expect("fixture compiles");
    let body = renderer
        .render_body("layouts/base.html", &context)
        .expect("fits in the default fuel and output limits");
    assert_eq!(body.matches(r#"<li class="service">"#).count(), 300);
    // Fuel is per render, not per renderer.
    let again = renderer
        .render_body("layouts/base.html", &context)
        .expect("fuel is not shared between renders");
    assert_eq!(again, body);
}
