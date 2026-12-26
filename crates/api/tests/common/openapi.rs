//! Checks real responses against `api/openapi.yaml`.
//!
//! A deliberately small JSON Schema reader: it knows the keywords the
//! contract uses and fails on any other, so none is silently ignored.
//! Response schemas are open, because clients must accept new fields, but a
//! field the contract does not list fails here: the server documents it.

use std::sync::LazyLock;

use jiff::Timestamp;
use jiff::civil::Date;
use serde_json::Value;
use uuid::Uuid;

pub static CONTRACT: LazyLock<Value> = LazyLock::new(|| {
    serde_saphyr::from_str(include_str!("../../../../api/openapi.yaml")).expect("valid YAML")
});

/// Codes any address can answer; not repeated in every operation.
const ROUTING_CODES: [&str; 2] = ["not_found", "method_not_allowed"];

/// Panics unless the contract documents this response of `method path`.
pub fn check(method: &str, path: &str, status: u16, body: &Value) {
    let context = format!("{method} {path} -> {status}: {body}");
    let code = body["error"]["code"].as_str();
    if code.is_some_and(|code| ROUTING_CODES.contains(&code)) {
        validate(&reference("Error"), body, "$").unwrap_or_else(|e| panic!("{e}\n{context}"));
        return;
    }
    let operation = operation(method, path).unwrap_or_else(|| panic!("undocumented: {context}"));
    let response = response(&operation["responses"][status.to_string()]);
    assert!(response.is_object(), "undocumented status: {context}");
    if let Some(code) = code {
        let codes = response["x-error-codes"].as_array().expect("codes");
        assert!(codes.contains(&code.into()), "undocumented code: {context}");
    }
    let schema = &response["content"]["application/json"]["schema"];
    validate(schema, body, "$").unwrap_or_else(|e| panic!("{e}\n{context}"));
}

/// A response, which may be a reference to a shared one.
pub fn response(response: &'static Value) -> &'static Value {
    let pointer = response["$ref"].as_str();
    let shared = pointer.map(|pointer| CONTRACT.pointer(pointer.trim_start_matches('#')));
    shared.map_or(response, |shared| shared.expect("target"))
}

/// The operation whose templated path matches `path`.
fn operation(method: &str, path: &str) -> Option<&'static Value> {
    let path = path.split('?').next().expect("path");
    let segments: Vec<&str> = path.split('/').collect();
    let paths = CONTRACT["paths"].as_object().expect("paths");
    paths
        .iter()
        .filter(|(template, _)| {
            let template: Vec<&str> = template.split('/').collect();
            template.len() == segments.len()
                && template
                    .iter()
                    .zip(&segments)
                    .all(|(t, s)| t.starts_with('{') || t == s)
        })
        .find_map(|(_, item)| item.get(method.to_lowercase()))
}

pub fn reference(schema: &str) -> Value {
    serde_json::json!({ "$ref": format!("#/components/schemas/{schema}") })
}

pub fn validate(schema: &Value, value: &Value, at: &str) -> Result<(), String> {
    let schema = schema.as_object().ok_or(format!("{at}: no schema"))?;
    let mut properties = None;
    for (keyword, rule) in schema {
        let valid = match keyword.as_str() {
            "description" | "examples" | "example" | "default" => true,
            "$ref" => {
                let pointer = rule.as_str().expect("ref").trim_start_matches('#');
                validate(CONTRACT.pointer(pointer).expect("target"), value, at)?;
                true
            }
            "type" => match rule {
                Value::Array(types) => types.iter().any(|t| is_type(t, value)),
                rule => is_type(rule, value),
            },
            "enum" => rule.as_array().expect("enum").contains(value),
            "const" => rule == value,
            // Of numbers only: a `null` has neither.
            "minimum" => value.is_null() || value.as_i64() >= rule.as_i64(),
            "maximum" => value.is_null() || value.as_i64() <= rule.as_i64(),
            "maxItems" => value.as_array().map(|v| v.len() as u64) <= rule.as_u64(),
            "maxLength" => value.as_str().map(|v| v.chars().count() as u64) <= rule.as_u64(),
            "format" => value.as_str().is_none_or(|v| is_format(rule, v)),
            // Of objects only: a `null` lacks nothing.
            "required" => {
                let mut names = rule.as_array().expect("required").iter();
                !value.is_object()
                    || names.all(|name| value.get(name.as_str().expect("name")).is_some())
            }
            "items" => {
                for (i, item) in value.as_array().into_iter().flatten().enumerate() {
                    validate(rule, item, &format!("{at}[{i}]"))?;
                }
                true
            }
            "properties" => {
                properties = rule.as_object();
                true
            }
            "additionalProperties" => {
                assert_eq!(rule, &Value::Bool(false), "{at}: unsupported");
                true
            }
            other => return Err(format!("{at}: unsupported keyword {other}")),
        };
        if !valid {
            return Err(format!("{at}: {value} breaks {keyword}: {rule}"));
        }
    }
    for (name, item) in value.as_object().into_iter().flatten() {
        match properties.and_then(|p| p.get(name)) {
            Some(schema) => validate(schema, item, &format!("{at}.{name}"))?,
            // The fields are those of the referenced schema, checked above.
            None if schema.contains_key("$ref") => {}
            None => return Err(format!("{at}: undocumented field {name}")),
        }
    }
    Ok(())
}

fn is_type(name: &Value, value: &Value) -> bool {
    match name.as_str().expect("type") {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "boolean" => value.is_boolean(),
        "string" => value.is_string(),
        "integer" => value.is_i64() || value.is_u64(),
        "null" => value.is_null(),
        other => panic!("unsupported type {other}"),
    }
}

fn is_format(name: &Value, value: &str) -> bool {
    match name.as_str().expect("format") {
        "uuid" => Uuid::try_parse(value).is_ok(),
        "date" => value.parse::<Date>().is_ok(),
        "date-time" => value.parse::<Timestamp>().is_ok(),
        "email" => value.contains('@'),
        other => panic!("unsupported format {other}"),
    }
}
