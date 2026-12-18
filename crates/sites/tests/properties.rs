//! Property test: whatever a business types into a context value, the output
//! never contains script or an unsafe URL.

// Test helpers outside #[test] functions may panic on broken fixtures.
#![allow(clippy::expect_used)]

mod support;

use proptest::prelude::*;
use serde_json::json;
use support::{assert_safe, attribute_values, is_unsafe_url, render};

const TEMPLATE: &str = r#"<p>{{ v }}</p>
<a href="{{ v }}">a</a>
<a href={{ v }}>b</a>
<a href="tel:{{ v }}">c</a>
<img src="{{ v }}" alt="{{ v }}" class={{ v }}>
<div title='{{ v }}' class="x-{{ v }}">{{ v | safe_url }}</div>
<a href="{{ v | safe_url }}">d</a>"#;

fn hostile_value() -> impl Strategy<Value = String> {
    let prefix = prop::sample::select(vec![
        "",
        "javascript:",
        "JaVaScRiPt:",
        " javascript:",
        "\tjava\nscript:",
        "&#106;avascript:",
        "data:text/html,",
        "vbscript:",
        "//evil.example/",
        "/\\evil.example/",
        "<script>",
        "\"><script>",
        "' onerror='",
        "x onmouseover=",
        "</p><svg onload=",
        "<iframe src=",
        "{{",
        "{#",
        "{%",
    ]);
    (prefix, "[ -~\t\n\u{a0}\u{2028}]{0,24}").prop_map(|(prefix, rest)| format!("{prefix}{rest}"))
}

/// The WHATWG URL parser only ignores leading/trailing C0 controls and spaces
/// and ASCII tab/LF/CR: other Unicode whitespace before `//` keeps the URL a
/// same-site relative path (`https://site/%E2%80%A8//evil.example`).
#[test]
fn unicode_whitespace_before_slashes_stays_relative() {
    for value in [
        "\u{2028}//",
        "\u{2028}//evil.example",
        "\u{2029}//evil.example",
        "\u{85}//evil.example",
        "\u{a0}//evil.example",
        "\u{feff}//evil.example",
    ] {
        assert!(!is_unsafe_url(value), "{value:?}");
    }
}

/// ASCII tab/LF/CR and leading C0 controls are removed by browsers, so these
/// are protocol-relative: the helper flags them and the sanitizer drops them.
#[test]
fn ascii_whitespace_before_slashes_is_protocol_relative() {
    for value in [
        "\t//evil.example",
        "\n//evil.example",
        "/\t/evil.example",
        "\r\n//evil.example",
        " //evil.example",
        "\u{1}//evil.example",
    ] {
        assert!(is_unsafe_url(value), "{value:?}");
        let html = render(r#"<a href="{{ v }}">a</a>"#, &json!({ "v": value })).expect("renders");
        assert_safe(&html);
        assert!(
            attribute_values(&html, "href").is_empty(),
            "{value:?}: {html}"
        );
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    #[test]
    fn context_values_never_produce_script_or_unsafe_urls(value in hostile_value()) {
        let html = render(TEMPLATE, &json!({ "v": value })).expect("renders");
        assert_safe(&html);
        prop_assert!(!html.to_ascii_lowercase().contains("<script"));
    }
}
