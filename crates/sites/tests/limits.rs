//! Denial-of-service limits: runaway templates fail fast instead of hanging.

// Test helpers outside #[test] functions may panic on broken fixtures.
#![allow(clippy::expect_used)]

mod support;

use std::time::{Duration, Instant};

use serde_json::json;
use support::render;
use tempro_sites::{Limits, SiteError, SiteRenderer, TemplateSet};

/// The error and all its sources, so nested include errors are visible.
fn chain(error: &SiteError) -> String {
    let mut text = error.to_string();
    let mut source = std::error::Error::source(error);
    while let Some(cause) = source {
        text.push_str(" / ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

fn assert_fails_fast(source: &str) -> SiteError {
    let started = Instant::now();
    let error = render(source, &json!({})).expect_err("template must be stopped");
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "took {:?}",
        started.elapsed()
    );
    error
}

#[test]
fn huge_loops_run_out_of_fuel() {
    let error = assert_fails_fast(
        "{% for a in range(1000) %}{% for b in range(1000) %}{% for c in range(1000) %}{% endfor %}{% endfor %}{% endfor %}",
    );
    assert!(error.to_string().contains("fuel"), "{error}");
}

#[test]
fn recursive_macros_hit_the_recursion_limit() {
    let error = assert_fails_fast("{% macro f() %}{{ f() }}{% endmacro %}{{ f() }}");
    assert!(error.to_string().contains("recursion"), "{error}");
}

#[test]
fn recursive_loops_hit_the_recursion_limit() {
    let error = assert_fails_fast("{% for x in [1] recursive %}{{ loop([1]) }}{% endfor %}");
    assert!(error.to_string().contains("recursion"), "{error}");
}

#[test]
fn self_including_templates_hit_the_recursion_limit() {
    let set = TemplateSet::from_sources([
        ("a.html", r#"{% include "b.html" %}"#),
        ("b.html", r#"{% include "a.html" %}"#),
    ])
    .expect("valid set");
    let error = SiteRenderer::new(set)
        .expect("compiles")
        .render_body("a.html", &json!({}))
        .expect_err("must stop");
    assert!(chain(&error).contains("recursion"), "{}", chain(&error));
}

#[test]
fn oversized_output_is_rejected() {
    let set = TemplateSet::from_sources([("page.html", r#"{{ "x" * 2000 }}"#)]).expect("valid set");
    let limits = Limits {
        max_output_bytes: 1000,
        ..Limits::default()
    };
    let error = SiteRenderer::with_limits(set, limits)
        .expect("compiles")
        .render_body("page.html", &json!({}))
        .expect_err("too large");
    assert!(
        matches!(error, SiteError::OutputTooLarge { limit: 1000 }),
        "{error}"
    );
}

#[test]
fn missing_values_are_errors_but_optional_checks_work() {
    assert!(render("{{ missing }}", &json!({})).is_err());
    assert!(render("{{ business.missing.deeper }}", &json!({ "business": {} })).is_err());
    let html = render(
        "{% if business.region %}{{ business.region }}{% else %}none{% endif %}|{{ locale | default('en') }}",
        &json!({ "business": {} }),
    )
    .expect("optional checks render");
    assert_eq!(html, "none|en");
}

#[test]
fn unknown_templates_fail() {
    let set = TemplateSet::from_sources([("page.html", "x")]).expect("valid set");
    let renderer = SiteRenderer::new(set).expect("compiles");
    assert!(renderer.render_body("other.html", &json!({})).is_err());
    assert!(matches!(
        renderer.render_body("../page.html", &json!({})),
        Err(SiteError::InvalidTemplateName(_))
    ));
}

#[test]
fn syntax_errors_fail_at_build_time() {
    let set = TemplateSet::from_sources([("page.html", "{% if %}")]).expect("valid set");
    assert!(matches!(
        SiteRenderer::new(set),
        Err(SiteError::Template(_))
    ));
}

#[test]
fn safe_url_filter_is_registered() {
    let html = render(
        r#"<a href="{{ a | safe_url }}">a</a><a href="{{ b | safe_url }}">b</a>"#,
        &json!({ "a": "javascript:alert(1)", "b": "tel:+34600" }),
    )
    .expect("renders");
    // An empty href (not a removed one) shows the filter ran before the sanitizer.
    assert!(
        html.contains(r#"<a href="" rel="noopener noreferrer">a</a>"#),
        "{html}"
    );
    assert!(html.contains(r#"href="tel:+34600""#), "{html}");
}

/// Renders large literal markup: raw text adds no expression nesting, so the
/// template size cap is lifted to test the output limits on their own.
fn render_markup(source: &str) -> Result<String, SiteError> {
    let limits = Limits {
        max_template_bytes: usize::MAX,
        ..Limits::default()
    };
    let set = TemplateSet::from_sources([("page.html", source)])?;
    SiteRenderer::with_limits(set, limits)?.render_body("page.html", &json!({}))
}

fn assert_rejected_quickly(source: &str) -> SiteError {
    let started = Instant::now();
    let error = render_markup(source).expect_err("markup must be rejected");
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "took {:?}",
        started.elapsed()
    );
    error
}

#[test]
fn deep_nesting_is_rejected_before_sanitizing() {
    let looped = "{% for i in range(5000) %}<div>{% endfor %}".to_owned();
    for source in [
        looped,
        "<div>".repeat(5000),
        "<b><i><u><s><em><strong><div>".repeat(1000),
        // End tags that close nothing and self-closing non-void elements
        // must not hide nesting.
        "<div></span>".repeat(200),
        "<div/>".repeat(200),
        // The parser keeps (and re-nests) formatting elements that a block
        // end tag closed, and moves blocks out of misnested formatting ones.
        "<b><div></b>".repeat(200),
        "<div><b><i><u><s></div>x".repeat(40),
    ] {
        let error = assert_rejected_quickly(&source);
        assert!(
            matches!(error, SiteError::MarkupTooDeep { limit: 128 }),
            "{error}"
        );
    }
}

#[test]
fn too_many_tags_are_rejected_before_sanitizing() {
    let error = assert_rejected_quickly("{% for i in range(30000) %}<br>{% endfor %}");
    assert!(
        matches!(error, SiteError::TooManyTags { limit: 20_000 }),
        "{error}"
    );
}

#[test]
fn default_output_limit_is_256_kib() {
    let error = assert_fails_fast(r#"{{ "x" * 300000 }}"#);
    assert!(
        matches!(error, SiteError::OutputTooLarge { limit: 262_144 }),
        "{error}"
    );
}

#[test]
fn worst_case_markup_within_the_limits_sanitizes_quickly() {
    let limits = Limits::default();
    // The `<b>` elements below add the last level.
    let mut html = "<div>".repeat(limits.max_nesting_depth - 1);
    let pairs = (limits.max_tags - limits.max_nesting_depth) / 2;
    html.push_str(&"<b>x</b>".repeat(pairs));
    html.push_str(&"x".repeat(limits.max_output_bytes - html.len()));
    let started = Instant::now();
    render_markup(&html).expect("within the limits");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn join_is_bounded_by_the_output_limit() {
    for source in [
        r#"{% set l = ["a" * 100000] * 100 %}{{ l|join|length }}"#,
        r#"{% set l = ["a" * 100000] * 100 %}{{ l|join("")|length }}"#,
        r#"{% set l = ["a"] * 1000 %}{{ l|join("b" * 10000)|length }}"#,
    ] {
        let error = assert_fails_fast(source);
        assert!(chain(&error).contains("join"), "{}", chain(&error));
    }
    let html = render(r#"{{ ["a", "b"]|join(", ") }}"#, &json!({})).expect("small join");
    assert_eq!(html, "a, b");
}

#[test]
fn string_growth_is_bounded_by_fuel() {
    for source in [
        r#"{{ ("a" * 100000000)|length }}"#,
        r#"{% set s = "a" * 10000 %}{{ s|replace("a", "a" * 10000)|length }}"#,
    ] {
        let error = assert_fails_fast(source);
        assert!(chain(&error).contains("fuel"), "{}", chain(&error));
    }
}

#[test]
fn only_allowlisted_filters_tests_and_functions_exist() {
    for source in [
        "{{ debug() }}",
        "{{ dict(a=1) }}",
        "{{ namespace() }}",
        r#"{{ "%s"|format("a") }}"#,
        r#"{{ "a"|indent(4) }}"#,
        "{{ [1]|pprint }}",
        "{{ {'a': 1}|dictsort }}",
        "{{ 'a' is filter }}",
    ] {
        assert!(
            render(source, &json!({})).is_err(),
            "{source} must not be available"
        );
    }
    let html = render(
        concat!(
            r#"{{ "Ab"|lower }} {{ "ab"|upper }} {{ "ab cd"|title }} {{ "ab"|capitalize }} "#,
            r#"{{ " x "|trim }} {{ [1, 2]|length }} {{ [1, 2]|first }} {{ [1, 2]|last }} "#,
            r#"{{ missing|default("d") }} {{ "a b"|replace(" ", "") }} {{ "<"|escape }} "#,
            r#"{{ x is defined }} {{ none is none }} {{ "ab" is startingwith("a") }} "#,
            r#"{{ "ab" is endingwith("b") }} {{ 2 is even }} {{ 1 in [1] }} {{ range(3)|length }}"#
        ),
        &json!({ "x": 1 }),
    )
    .expect("allowlisted filters render");
    assert_eq!(
        html,
        "ab AB Ab Cd Ab x 2 1 2 d ab &lt; True True True True True True 3"
    );
}

#[test]
fn length_first_and_last_reject_missing_values() {
    for source in [
        "{{ missing|length }}",
        "{{ missing|first }}",
        "{{ missing|last }}",
    ] {
        assert!(render(source, &json!({})).is_err(), "{source}");
    }
}

// Deeply nested expressions must not overflow the caller's stack.

/// Default `max_template_bytes`.
const TEMPLATE_CAP: usize = 16 * 1024;

/// `{{ prefix unit* suffix }}` padded with units up to `TEMPLATE_CAP` bytes.
fn deep_chain(prefix: &str, unit: &str, suffix: &str) -> String {
    let fixed = "{{ ".len() + prefix.len() + suffix.len() + " }}".len();
    let units = (TEMPLATE_CAP - fixed) / unit.len();
    format!("{{{{ {prefix}{}{suffix} }}}}", unit.repeat(units))
}

/// Runs `f` on a thread with a 2 MiB stack, like a default spawned worker.
fn on_small_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(f)
        .expect("spawn")
        .join()
        .expect("no panic")
}

#[test]
fn deep_chains_at_the_byte_cap_do_not_overflow() {
    let cases = [
        ("", "-", "1"),
        ("", "not ", "true"),
        ("1", "|default(1)", ""),
        ("x", ".a", ""),
        ("x", "[0]", ""),
        ("range", "(1)", ""),
        ("1", " + 1", ""),
        ("1", " ~ 1", ""),
        ("true", " and true", ""),
        ("1", " is defined", ""),
    ];
    for (prefix, unit, suffix) in cases {
        let source = deep_chain(prefix, unit, suffix);
        assert!(source.len() <= TEMPLATE_CAP);
        on_small_stack(move || {
            let set = TemplateSet::from_sources([("p.html", source)]).expect("set");
            if let Ok(renderer) = SiteRenderer::new(set) {
                // Any outcome but a crash is fine.
                let _ = renderer.render_body("p.html", &json!({ "x": 1 }));
            }
        });
    }
}

#[test]
fn templates_over_the_byte_cap_are_rejected() {
    assert_eq!(Limits::default().max_template_bytes, TEMPLATE_CAP);
    let set = TemplateSet::from_sources([("p.html", "x".repeat(TEMPLATE_CAP + 1))]).expect("set");
    let error = SiteRenderer::new(set).expect_err("too large");
    assert!(
        matches!(&error, SiteError::TemplateTooLarge { name, limit } if name == "p.html" && *limit == TEMPLATE_CAP),
        "{error}"
    );
}
