//! Allowlist HTML sanitizer applied to every rendered page body.
//!
//! Decisions (see also the crate documentation):
//!
//! * **Fragments only.** ammonia parses its input as a fragment, so the
//!   template's `<html>`, `<head>` and `<body>` tags (and their attributes) are
//!   dropped and `<title>` is removed with its content. The document shell and
//!   head are built by trusted code ([`PageHead`](crate::PageHead)).
//! * **No CSS from templates.** `<style>` elements (with their content) and
//!   `style` attributes are removed: CSS can exfiltrate data through `url()`
//!   and selectors. Templates ship a static stylesheet and theme options are
//!   served through [`theme_css`](crate::theme_css).
//! * **No embeds.** No `iframe` (maps are plain links), `object`, `embed`,
//!   `svg`, `math`, `form` or form controls.
//! * **URLs**: `https:`, `tel:`, `mailto:`, fragments and same-site relative
//!   URLs. Protocol-relative (`//host`) and backslash URLs are removed, and so
//!   is plain `http:`. The check runs on the parsed DOM, so entities, leading
//!   whitespace, embedded tabs/newlines and mixed case cannot hide a scheme.
//! * Every link gets `rel="noopener noreferrer"`; `target` is not allowed.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use ammonia::{Builder, UrlRelative};

use crate::SiteError;

/// Elements templates may produce.
const TAGS: &[&str] = &[
    "a",
    "abbr",
    "address",
    "article",
    "aside",
    "b",
    "blockquote",
    "br",
    "caption",
    "cite",
    "code",
    "col",
    "colgroup",
    "dd",
    "del",
    "details",
    "dfn",
    "div",
    "dl",
    "dt",
    "em",
    "figcaption",
    "figure",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "hr",
    "i",
    "img",
    "ins",
    "kbd",
    "li",
    "main",
    "mark",
    "nav",
    "ol",
    "p",
    "picture",
    "pre",
    "q",
    "s",
    "section",
    "small",
    "source",
    "span",
    "strong",
    "sub",
    "summary",
    "sup",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "time",
    "tr",
    "u",
    "ul",
    "wbr",
];

/// Elements removed together with everything inside them.
const CLEAN_CONTENT_TAGS: &[&str] = &[
    "script",
    "style",
    "title",
    "template",
    "noscript",
    "iframe",
    "frame",
    "frameset",
    "object",
    "embed",
    "applet",
    "svg",
    "math",
    "textarea",
    "select",
    "option",
    "button",
    "xmp",
    "noembed",
    "noframes",
    "plaintext",
];

/// Attributes allowed on every element (plus `aria-*`).
const GENERIC_ATTRIBUTES: &[&str] = &["class", "id", "lang", "dir", "role", "title", "hidden"];

/// Attributes allowed on specific elements.
const TAG_ATTRIBUTES: &[(&str, &[&str])] = &[
    ("a", &["href", "hreflang"]),
    (
        "img",
        &[
            "src", "srcset", "sizes", "alt", "width", "height", "loading", "decoding",
        ],
    ),
    (
        "source",
        &["srcset", "sizes", "media", "type", "width", "height"],
    ),
    ("td", &["colspan", "rowspan", "headers"]),
    ("th", &["colspan", "rowspan", "headers", "scope", "abbr"]),
    ("col", &["span"]),
    ("colgroup", &["span"]),
    ("ol", &["start", "reversed", "type"]),
    ("li", &["value"]),
    ("time", &["datetime"]),
    ("details", &["open"]),
];

/// URL schemes kept in `href`, `src` and `srcset`.
const URL_SCHEMES: &[&str] = &["https", "tel", "mailto"];

static SANITIZER: LazyLock<Builder<'static>> = LazyLock::new(builder);

fn builder() -> Builder<'static> {
    let mut builder = Builder::empty();
    builder
        .tags(TAGS.iter().copied().collect())
        .clean_content_tags(CLEAN_CONTENT_TAGS.iter().copied().collect())
        .generic_attributes(GENERIC_ATTRIBUTES.iter().copied().collect())
        .generic_attribute_prefixes(HashSet::from(["aria-"]))
        .tag_attributes(
            TAG_ATTRIBUTES
                .iter()
                .map(|&(tag, attributes)| (tag, attributes.iter().copied().collect()))
                .collect::<HashMap<_, HashSet<_>>>(),
        )
        .url_schemes(URL_SCHEMES.iter().copied().collect())
        .url_relative(UrlRelative::Custom(Box::new(same_site_relative)))
        .link_rel(Some("noopener noreferrer"))
        .strip_comments(true);
    builder
}

/// Keeps relative URLs that stay on the same site; removes protocol-relative
/// (`//host`, `/\\host`) URLs, anything with a backslash (browsers treat it
/// as a slash) and anything with a `:` before the first `/`, `?` or `#`, which
/// only a malformed scheme would have.
fn same_site_relative(url: &str) -> Option<Cow<'_, str>> {
    let normalized: String = url
        .trim_start_matches(|c: char| c.is_ascii_whitespace() || c.is_ascii_control())
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect();
    let mut chars = normalized.chars();
    let protocol_relative = matches!(
        (chars.next(), chars.next()),
        (Some('/' | '\\'), Some('/' | '\\'))
    );
    let first_segment = normalized.split(['/', '?', '#']).next().unwrap_or_default();
    if protocol_relative || normalized.contains('\\') || first_segment.contains(':') {
        None
    } else {
        Some(Cow::Borrowed(url))
    }
}

/// Elements that never have content, so their start tags do not nest.
const VOID_TAGS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "keygen", "link", "meta", "param",
    "source", "track", "wbr",
];

/// Formatting elements: the HTML parser keeps them active when a block end
/// tag closes them and re-opens them before later content.
const FORMATTING_TAGS: &[&str] = &[
    "a", "b", "big", "code", "em", "font", "i", "nobr", "s", "small", "strike", "strong", "tt", "u",
];

/// Linear pre-scan run before [`sanitize_fragment`]: the HTML parser's work
/// grows quadratically with nesting depth, so deep or tag-heavy markup is
/// rejected before it is parsed.
///
/// The scan errs on the side of counting more than the parser would: tags
/// end at the first `>` (quotes are not tracked), comments and raw text are
/// scanned like markup, end tags only close an element that is open (as the
/// parser ignores stray ones) and self-closing syntax on non-void elements
/// still opens them (as in HTML). Formatting elements are only closed by their
/// own end tag, and that end tag leaves the elements opened after them open,
/// which models how the parser re-opens formatting elements and moves blocks
/// out of misnested ones. Optional end tags that are omitted (`<li>` without
/// `</li>`) count as nesting.
pub(crate) fn check_markup(html: &str, max_depth: usize, max_tags: usize) -> Result<(), SiteError> {
    let mut open: Vec<&str> = Vec::new();
    let mut tags = 0_usize;
    let mut rest = html;
    while let Some(index) = rest.find('<') {
        let after = &rest[index + 1..];
        let (closing, name) = match after.as_bytes().first() {
            Some(c) if c.is_ascii_alphabetic() => (false, after),
            Some(b'/') => (true, &after[1..]),
            Some(b'!' | b'?') => (false, ""),
            _ => {
                rest = after;
                continue;
            }
        };
        tags += 1;
        if tags > max_tags {
            return Err(SiteError::TooManyTags { limit: max_tags });
        }
        let name_end = name
            .find(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
            .unwrap_or(name.len());
        let name = &name[..name_end];
        let is_void = VOID_TAGS.iter().any(|tag| tag.eq_ignore_ascii_case(name));
        if closing {
            if let Some(position) = open.iter().rposition(|tag| tag.eq_ignore_ascii_case(name)) {
                if is_formatting(name) {
                    open.remove(position);
                } else {
                    let kept: Vec<&str> = open
                        .drain(position..)
                        .filter(|tag| is_formatting(tag))
                        .collect();
                    open.extend(kept);
                }
            }
        } else if !name.is_empty() && !is_void {
            open.push(name);
            if open.len() > max_depth {
                return Err(SiteError::MarkupTooDeep { limit: max_depth });
            }
        }
        match after.find('>') {
            Some(end) => rest = &after[end + 1..],
            None => break,
        }
    }
    Ok(())
}

fn is_formatting(name: &str) -> bool {
    FORMATTING_TAGS
        .iter()
        .any(|tag| tag.eq_ignore_ascii_case(name))
}

/// Sanitizes an HTML fragment (the body of a business page).
///
/// This is the security boundary of business sites: the output only contains
/// allowlisted elements and attributes, and URL attributes only keep
/// `https:`, `tel:` and `mailto:` URLs, fragments and same-site relative URLs.
///
/// Its cost grows quadratically with nesting depth and it has no size limit
/// of its own: [`SiteRenderer`](crate::SiteRenderer) bounds the input first.
#[must_use]
pub fn sanitize_fragment(html: &str) -> String {
    SANITIZER.clean(html).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowlists_are_consistent() {
        for tag in CLEAN_CONTENT_TAGS {
            assert!(!TAGS.contains(tag), "{tag} is both allowed and cleaned");
        }
        for (tag, _) in TAG_ATTRIBUTES {
            assert!(TAGS.contains(tag), "attributes for unknown tag {tag}");
        }
        // Building the sanitizer panics on inconsistent configuration.
        assert_eq!(sanitize_fragment("<p>ok</p>"), "<p>ok</p>");
    }

    #[test]
    fn relative_urls() {
        for url in ["/book", "book", "#main", "?q=1", "./a.html", "../a.html"] {
            assert_eq!(same_site_relative(url).as_deref(), Some(url), "{url}");
        }
        for url in [
            "//evil.example",
            "/\\evil",
            "\\\\evil",
            " //evil",
            "\t/\n/evil",
            "/a\\b",
            "\u{fffd}javascript:alert(1)",
            "x:y",
        ] {
            assert_eq!(same_site_relative(url), None, "{url:?}");
        }
    }
}
