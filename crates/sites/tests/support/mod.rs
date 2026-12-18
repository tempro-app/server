//! Helpers shared by the integration tests.

#![allow(dead_code)]

use serde_json::Value;
use tempro_sites::{SiteError, SiteRenderer, TemplateSet};

/// Renders a single template named `page.html` and sanitizes it.
pub(crate) fn render(source: &str, context: &Value) -> Result<String, SiteError> {
    let set = TemplateSet::from_sources([("page.html", source)])?;
    SiteRenderer::new(set)?.render_body("page.html", context)
}

/// One start or end tag of sanitized output.
#[derive(Debug)]
pub(crate) struct Tag {
    pub(crate) name: String,
    pub(crate) attributes: Vec<(String, String)>,
}

fn decode(value: &str) -> String {
    value
        .replace("&quot;", "\"")
        .replace("&nbsp;", "\u{a0}")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Scans the tags of sanitized output.
///
/// The sanitizer serializes canonically: `<` in text is always escaped, and
/// attribute values are always double quoted with `"` escaped, so a small
/// scanner is exact here (it is not meant for arbitrary HTML).
pub(crate) fn tags(html: &str) -> Vec<Tag> {
    let mut tags = Vec::new();
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        let mut chars = rest[start + 1..].char_indices().peekable();
        let mut name = String::new();
        while let Some(&(_, c)) = chars.peek() {
            if c.is_whitespace() || c == '>' {
                break;
            }
            name.push(c);
            chars.next();
        }
        let mut attributes = Vec::new();
        let mut end = rest.len() - start - 1;
        loop {
            while chars.peek().is_some_and(|&(_, c)| c.is_whitespace()) {
                chars.next();
            }
            match chars.next() {
                None => break,
                Some((index, '>')) => {
                    end = index;
                    break;
                }
                Some((_, first)) => {
                    let mut attribute = String::from(first);
                    while let Some(&(_, c)) = chars.peek() {
                        if c == '=' || c == '>' || c.is_whitespace() {
                            break;
                        }
                        attribute.push(c);
                        chars.next();
                    }
                    let mut value = String::new();
                    if chars.peek().is_some_and(|&(_, c)| c == '=') {
                        chars.next();
                        assert_eq!(chars.next().map(|(_, c)| c), Some('"'), "unquoted value");
                        for (_, c) in chars.by_ref() {
                            if c == '"' {
                                break;
                            }
                            value.push(c);
                        }
                    }
                    attributes.push((attribute.to_ascii_lowercase(), decode(&value)));
                }
            }
        }
        tags.push(Tag {
            name: name.to_ascii_lowercase(),
            attributes,
        });
        rest = &rest[start + 1 + end..];
    }
    tags
}

/// Values of the given attribute on any element, entity-decoded.
pub(crate) fn attribute_values(html: &str, attribute: &str) -> Vec<String> {
    tags(html)
        .into_iter()
        .flat_map(|tag| tag.attributes)
        .filter(|(name, _)| name == attribute)
        .map(|(_, value)| value)
        .collect()
}

/// Whether a browser could resolve `value` to another site or a non-allowed
/// scheme.
///
/// Models the WHATWG URL parser's preprocessing exactly: leading and trailing
/// C0 controls and spaces are stripped and ASCII tab/LF/CR are removed
/// anywhere. Nothing else is ignored, so `"\u{2028}//host"` stays a relative
/// path (`/%E2%80%A8//host`) while `"\t//host"` is protocol-relative.
pub(crate) fn is_unsafe_url(value: &str) -> bool {
    let normalized: String = value
        .trim_matches(|c: char| c <= ' ')
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect::<String>()
        .to_ascii_lowercase();
    // Anything before a ':' in the first segment counts as a scheme, even if a
    // browser would not parse it as one (stricter than needed).
    let scheme = normalized
        .split_once(':')
        .filter(|(before, _)| !before.contains(['/', '?', '#']))
        .map(|(scheme, _)| scheme);
    match scheme {
        Some(scheme) => !matches!(scheme, "https" | "tel" | "mailto"),
        // Relative URLs must stay on the same site.
        None => normalized.starts_with("//") || normalized.contains('\\'),
    }
}

/// URLs of a `srcset` value: candidates are split on ASCII whitespace only,
/// as in the HTML spec.
fn srcset_urls(value: &str) -> impl Iterator<Item = &str> {
    value.split(',').filter_map(|candidate| {
        candidate
            .split(|c: char| c.is_ascii_whitespace())
            .find(|part| !part.is_empty())
    })
}

const FORBIDDEN_ELEMENTS: [&str; 22] = [
    "script", "style", "iframe", "frame", "frameset", "object", "embed", "form", "svg", "math",
    "meta", "base", "link", "template", "noscript", "button", "input", "textarea", "select",
    "title", "head", "html",
];

const FORBIDDEN_ATTRIBUTES: [&str; 8] = [
    "style",
    "srcdoc",
    "formaction",
    "action",
    "http-equiv",
    "xlink:href",
    "target",
    "ping",
];

/// Asserts that sanitized output contains nothing executable or unsafe.
pub(crate) fn assert_safe(html: &str) {
    assert!(
        !html.to_ascii_lowercase().contains("<script"),
        "script in {html}"
    );
    for tag in tags(html) {
        let element = tag.name.trim_start_matches('/');
        assert!(
            !FORBIDDEN_ELEMENTS.contains(&element),
            "element {element} in {html}"
        );
        for (name, value) in &tag.attributes {
            assert!(
                !name.starts_with("on") && !FORBIDDEN_ATTRIBUTES.contains(&name.as_str()),
                "attribute {name} in {html}"
            );
            if matches!(name.as_str(), "href" | "src" | "cite") {
                assert!(!is_unsafe_url(value), "unsafe {name}={value:?} in {html}");
            }
            if name == "srcset" {
                for url in srcset_urls(value) {
                    assert!(!is_unsafe_url(url), "unsafe srcset {value:?} in {html}");
                }
            }
        }
    }
}
