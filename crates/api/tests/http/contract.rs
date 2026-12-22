//! The contract itself: its routes exist and its examples follow its schemas.

use axum::body::Body;
use axum::http::Request;
use serde_json::Value;

use super::common::openapi::{CONTRACT, validate};
use super::common::support::sqlite;
use super::common::{Api, send};

/// Calls `visit` with every `(method, path, operation)`.
fn operations() -> impl Iterator<Item = (&'static str, &'static str, &'static Value)> {
    let paths = CONTRACT["paths"].as_object().expect("paths");
    paths.iter().flat_map(|(path, item)| {
        let item = item.as_object().expect("operations");
        item.iter()
            .map(|(method, operation)| (method.as_str(), path.as_str(), operation))
    })
}

#[tokio::test]
async fn every_documented_operation_is_served() {
    let env = sqlite().await;
    let api = Api::new(env.store.clone(), 1).await;
    let mut served = 0;
    for (method, path, _) in operations() {
        let slug = api.business.settings.slug.as_str();
        let request = Request::builder()
            .method(method.to_uppercase().as_str())
            .uri(path.replace("{slug}", slug))
            .body(Body::empty())
            .expect("request");
        let reply = send(&api.router, request).await;
        let (_, code) = reply.code();
        assert!(
            !["not_found", "method_not_allowed"].contains(&code),
            "{method} {path}: {code}"
        );
        served += 1;
    }
    assert_eq!(served, 9);
}

#[test]
fn every_example_follows_its_schema() {
    let mut checked = 0;
    let mut check = |media: &Value, context: &str| {
        let media = &media["content"]["application/json"];
        if let Some(example) = media.get("example") {
            validate(&media["schema"], example, "$").unwrap_or_else(|e| panic!("{context}: {e}"));
            checked += 1;
        }
    };
    for (method, path, operation) in operations() {
        check(&operation["requestBody"], &format!("{method} {path}"));
        for (status, response) in operation["responses"].as_object().expect("responses") {
            check(response, &format!("{method} {path} {status}"));
        }
    }
    assert_eq!(checked, 11);
    let error = &CONTRACT["components"]["schemas"]["Error"];
    validate(error, &error["example"], "$").expect("error example");
}
