//! Regression suite: every known way a template (or a context value) tried to
//! get script or an unsafe URL past the templates repository validator.
//!
//! The server does not rely on that validator: each case must come out of the
//! renderer + sanitizer without anything executable.

// Test helpers outside #[test] functions may panic on broken fixtures.
#![allow(clippy::expect_used)]

mod support;

use serde_json::{Value, json};
use support::{assert_safe, attribute_values, render};

fn context() -> Value {
    json!({
        "evil": "javascript:alert(1)",
        "x": "javascript:alert(1)",
        "c": false,
        "name": "Sol",
        "html": "<script>alert(1)</script>",
    })
}

fn rendered(source: &str) -> String {
    let html = render(source, &context()).expect("template renders");
    assert_safe(&html);
    let lower = html.to_ascii_lowercase();
    for needle in ["javascript:", "vbscript:", "data:", "<script"] {
        assert!(!lower.contains(needle), "found {needle:?} in {html}");
    }
    html
}

#[test]
fn comment_marker_built_from_expressions() {
    let html = rendered(r##"{{ {"a": {"b": 1}} ~ "{#" }}<a href="{{ evil }}">x</a>{{ "#}" }}"##);
    assert!(html.contains(">x</a>"), "{html}");
}

#[test]
fn comment_marker_built_from_expressions_hiding_script() {
    rendered(r##"{{ {"a": {"b": 1}} ~ "{#" }}<script>alert(1)</script>{{ "#}" }}"##);
}

#[test]
fn raw_blocks_hiding_script() {
    rendered("{% raw %}{{{% endraw %}<script>alert(1)</script>{% raw %}}}{% endraw %}");
}

#[test]
fn raw_block_closing_style_element() {
    rendered("<style>{% raw %}</style>{{<script>alert(1)</script>}}{% endraw %}");
}

#[test]
fn literal_prefix_inside_conditional_block() {
    let html = rendered(r#"<a href="{% if c %}tel:{% endif %}{{ x }}">call</a>"#);
    assert!(attribute_values(&html, "href").is_empty(), "{html}");
}

#[test]
fn quote_inside_expression_string() {
    let html =
        rendered(r#"<img src="/logo.png" alt="{{ name ~ "'s logo" }}"><script>alert(1)</script>"#);
    assert_eq!(attribute_values(&html, "alt"), ["Sol's logo"]);
}

#[test]
fn whitespace_and_entities_before_scheme() {
    for source in [
        r#"<a href="&#32;{{ x }}">x</a>"#,
        r#"<a href="&#9;javascript:alert(1)">x</a>"#,
        r#"<a href=" JaVaScRiPt:alert(1)">x</a>"#,
        r#"<a href="java&#x09;script:alert(1)">x</a>"#,
        r#"<a href="&#x6A;avascript:alert(1)">x</a>"#,
        r#"<a href="&#106;&#97;&#118;&#97;&#115;&#99;&#114;&#105;&#112;&#116;&#58;alert(1)">x</a>"#,
        r#"<a href="javascript&colon;alert(1)">x</a>"#,
        "<a href=\"\u{0}javascript:alert(1)\">x</a>",
        r#"<a href="vbscript:msgbox(1)">x</a>"#,
    ] {
        let html = rendered(source);
        assert!(
            attribute_values(&html, "href").is_empty(),
            "{source}: {html}"
        );
    }
}

#[test]
fn data_urls_are_stripped() {
    let html = rendered(
        r#"<a href="data:text/html;base64,PHNjcmlwdD5hbGVydCgxKTwvc2NyaXB0Pg==">x</a><img src="data:image/svg+xml,<svg onload=alert(1)>" alt="">"#,
    );
    assert!(attribute_values(&html, "href").is_empty(), "{html}");
    assert!(attribute_values(&html, "src").is_empty(), "{html}");
}

#[test]
fn tag_names_built_by_expressions_or_comments() {
    rendered(r#"<{{ "script" }}>alert(1)</{{ "script" }}>"#);
    rendered("<scr{# #}ipt>alert(1)</scr{# #}ipt>");
    let html = rendered(r#"<a href{# c #}="javascript:alert(1)">x</a>"#);
    assert!(attribute_values(&html, "href").is_empty(), "{html}");
}

#[test]
fn dangerous_elements_and_attributes() {
    for source in [
        r#"<iframe srcdoc="<script>alert(1)</script>"></iframe>"#,
        r#"<img src="/x.png" onerror="alert(1)" alt="">"#,
        r#"<a href="/x" onclick="alert(1)" onmouseover="alert(1)">x</a>"#,
        "<svg><script>alert(1)</script></svg>",
        "<svg onload=alert(1)><a xlink:href=\"javascript:alert(1)\">x</a></svg>",
        r#"<math><mi xlink:href="javascript:alert(1)">x</mi></math>"#,
        // RUSTSEC-2026-0716.
        r#"<math><set href="javascript:alert(1)"><mi>x</mi></set></math>"#,
        r#"<meta http-equiv="refresh" content="0;url=javascript:alert(1)">"#,
        r#"<base href="https://evil.example/">"#,
        r#"<div style="background:url(javascript:alert(1))">x</div>"#,
        "<style>body{background:url(https://evil.example/leak)}</style>",
        r#"<iframe src="javascript:alert(1)"></iframe>"#,
        r#"<iframe src="https://www.google.com/maps/embed?pb=1"></iframe>"#,
        r#"<form action="javascript:alert(1)"><button formaction="javascript:alert(1)">go</button><input name="q"></form>"#,
        r#"<object data="javascript:alert(1)"></object><embed src="javascript:alert(1)">"#,
        r#"<link rel="stylesheet" href="https://evil.example/x.css">"#,
        "<template><script>alert(1)</script></template>",
        "<noscript><p title=\"</noscript><script>alert(1)</script>\"></p></noscript>",
        r#"<a href="/x" target="_blank">x</a>"#,
    ] {
        rendered(source);
    }
}

/// RUSTSEC-2026-0756 panics while filtering the CSS of an allowed `style`
/// attribute. It does not affect this server, which removes the attribute
/// without parsing it; this test keeps it that way.
#[test]
fn deeply_nested_css_in_a_style_attribute_is_removed() {
    let css = format!("color:{}{}", "(".repeat(2_000), ")".repeat(2_000));
    let html = rendered(&format!(r#"<div style="{css}">x</div>"#));
    assert_eq!(html, "<div>x</div>");
}

#[test]
fn protocol_relative_and_backslash_urls_are_stripped() {
    for source in [
        r#"<a href="//evil.example/">x</a>"#,
        r#"<a href="/\evil.example/">x</a>"#,
        r#"<a href="\\evil.example/">x</a>"#,
        r#"<img src="//evil.example/p.gif" alt="">"#,
        r#"<a href="http://example.com/">x</a>"#,
    ] {
        let html = rendered(source);
        assert!(
            attribute_values(&html, "href").is_empty(),
            "{source}: {html}"
        );
        assert!(
            attribute_values(&html, "src").is_empty(),
            "{source}: {html}"
        );
    }
}

#[test]
fn autoescape_cannot_be_bypassed_into_markup() {
    let html = rendered("{% autoescape false %}{{ html }}{% endautoescape %}<p>{{ html }}</p>");
    assert!(
        html.contains("<p>&lt;script&gt;alert(1)&lt;/script&gt;</p>"),
        "{html}"
    );
}

#[test]
fn safe_filter_is_not_available() {
    assert!(render("{{ html | safe }}", &context()).is_err());
}

#[test]
fn unquoted_attribute_injection() {
    let html = render(
        "<a href={{ v }}>x</a>",
        &json!({ "v": "/x onmouseover=alert(1)" }),
    )
    .expect("renders");
    assert_safe(&html);
}

#[test]
fn safe_markup_and_urls_are_kept() {
    let html = rendered(
        r##"<main id="main"><h1 class="title">Sol</h1>
        <a href="tel:+34600123456">call</a>
        <a href="mailto:hola@example.com">mail</a>
        <a href="https://maps.example.com/?q=1&amp;z=2">map</a>
        <a href="/book">book</a> <a href="#main">top</a>
        <img src="/media/a.jpg" srcset="/media/a.jpg 1x, /media/a@2x.jpg 2x" alt="A" width="240" height="240" loading="lazy">
        <section aria-labelledby="t" role="region"><table><tr><th scope="row">Mon</th><td>9-5</td></tr></table></section></main>"##,
    );
    assert_eq!(
        attribute_values(&html, "href"),
        [
            "tel:+34600123456",
            "mailto:hola@example.com",
            "https://maps.example.com/?q=1&z=2",
            "/book",
            "#main"
        ]
    );
    assert_eq!(attribute_values(&html, "rel").len(), 5);
    assert!(
        attribute_values(&html, "rel")
            .iter()
            .all(|rel| rel == "noopener noreferrer")
    );
    for fragment in [
        r#"<main id="main">"#,
        r#"<h1 class="title">Sol</h1>"#,
        r#"src="/media/a.jpg""#,
        r#"srcset="/media/a.jpg 1x, /media/a@2x.jpg 2x""#,
        r#"loading="lazy""#,
        r#"aria-labelledby="t""#,
        r#"role="region""#,
        r#"<th scope="row">Mon</th>"#,
    ] {
        assert!(html.contains(fragment), "missing {fragment} in {html}");
    }
}

#[test]
fn includes_cannot_leave_the_template_set() {
    for source in [
        r#"{% include "../../etc/passwd" %}"#,
        r#"{% include "/etc/passwd" %}"#,
        r#"{% include "C:/Windows/win.ini" %}"#,
        r#"{% extends "../layout.html" %}"#,
        r#"{% import "/etc/passwd" as x %}"#,
    ] {
        assert!(render(source, &context()).is_err(), "{source}");
    }
}
