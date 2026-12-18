//! Trusted document shell of a business page.

use crate::SiteError;

/// The `<head>` of a business page and the document-level attributes.
///
/// It is built by trusted server code from validated data, never by a
/// template: templates only contribute the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageHead {
    /// BCP 47 language tag for `<html lang>`, e.g. `es-ES`.
    pub lang: String,
    /// Text of `<title>`.
    pub title: String,
    /// Optional `<meta name="description">`.
    pub description: Option<String>,
    /// Same-origin absolute paths of stylesheets (`/sites/x/style.css`).
    pub stylesheets: Vec<String>,
    /// Classes for `<body>` (`[A-Za-z0-9_-]` tokens), e.g. a font choice.
    pub body_classes: Vec<String>,
}

/// Wraps a sanitized body in the trusted document shell.
pub(crate) fn document(head: &PageHead, body: &str) -> Result<String, SiteError> {
    if !is_language_tag(&head.lang) {
        return Err(SiteError::InvalidHead("lang must be a BCP 47 language tag"));
    }
    if !head
        .stylesheets
        .iter()
        .all(|href| is_same_origin_path(href))
    {
        return Err(SiteError::InvalidHead(
            "stylesheets must be same-origin absolute paths",
        ));
    }
    if !head.body_classes.iter().all(|class| is_class_token(class)) {
        return Err(SiteError::InvalidHead(
            "body classes must be [A-Za-z0-9_-] tokens",
        ));
    }

    let mut out = String::with_capacity(body.len() + 512);
    out.push_str("<!doctype html>\n<html lang=\"");
    out.push_str(&head.lang);
    out.push_str("\">\n<head>\n<meta charset=\"utf-8\">\n");
    out.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    out.push_str("<title>");
    push_escaped(&mut out, &head.title);
    out.push_str("</title>\n");
    if let Some(description) = &head.description {
        out.push_str("<meta name=\"description\" content=\"");
        push_escaped(&mut out, description);
        out.push_str("\">\n");
    }
    for href in &head.stylesheets {
        out.push_str("<link rel=\"stylesheet\" href=\"");
        push_escaped(&mut out, href);
        out.push_str("\">\n");
    }
    out.push_str("</head>\n<body");
    if !head.body_classes.is_empty() {
        out.push_str(" class=\"");
        out.push_str(&head.body_classes.join(" "));
        out.push('"');
    }
    out.push_str(">\n");
    out.push_str(body);
    out.push_str("\n</body>\n</html>\n");
    Ok(out)
}

/// Escapes text for HTML text content and double- or single-quoted attributes.
fn push_escaped(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
}

/// `language(-subtag)*`: 2-8 letters, then 1-8 alphanumeric subtags; at most
/// 35 bytes. Simplified BCP 47, enough to keep the attribute inert.
fn is_language_tag(tag: &str) -> bool {
    let mut subtags = tag.split('-');
    let primary_ok = subtags
        .next()
        .is_some_and(|p| (2..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphabetic()));
    tag.len() <= 35
        && primary_ok
        && subtags
            .all(|s| (1..=8).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// An absolute path on the same origin: starts with a single `/` and only
/// contains URL-safe ASCII (no backslash, quote, space or control character).
fn is_same_origin_path(href: &str) -> bool {
    href.starts_with('/')
        && !href.starts_with("//")
        && href
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._~-%?=&+".contains(&b))
}

fn is_class_token(class: &str) -> bool {
    !class.is_empty()
        && class
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head() -> PageHead {
        PageHead {
            lang: "es-ES".into(),
            title: "Sol & Co".into(),
            description: Some("Cuts \"and\" <fades>".into()),
            stylesheets: vec![
                "/sites/classic-barber/style.css".into(),
                "/sites/1/theme.css?v=3".into(),
            ],
            body_classes: vec!["font-serif".into()],
        }
    }

    #[test]
    fn builds_escaped_document_shell() {
        let html = document(&head(), "<p>hi</p>").unwrap();
        assert_eq!(
            html,
            "<!doctype html>\n<html lang=\"es-ES\">\n<head>\n<meta charset=\"utf-8\">\n\
             <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
             <title>Sol &amp; Co</title>\n\
             <meta name=\"description\" content=\"Cuts &quot;and&quot; &lt;fades&gt;\">\n\
             <link rel=\"stylesheet\" href=\"/sites/classic-barber/style.css\">\n\
             <link rel=\"stylesheet\" href=\"/sites/1/theme.css?v=3\">\n\
             </head>\n<body class=\"font-serif\">\n<p>hi</p>\n</body>\n</html>\n"
        );
    }

    #[test]
    fn omits_optional_parts() {
        let head = PageHead {
            description: None,
            stylesheets: vec![],
            body_classes: vec![],
            ..head()
        };
        let html = document(&head, "").unwrap();
        assert!(!html.contains("description"));
        assert!(!html.contains("<link"));
        assert!(html.contains("<body>\n"));
    }

    #[test]
    fn rejects_unsafe_lang() {
        for lang in [
            "",
            "es\" onload=\"x",
            "es_ES",
            "-es",
            "es-",
            "a-very-long-language-tag-x-y-z-w-v-u-t-s",
        ] {
            let head = PageHead {
                lang: lang.into(),
                ..head()
            };
            assert!(
                matches!(document(&head, ""), Err(SiteError::InvalidHead(_))),
                "{lang:?}"
            );
        }
    }

    #[test]
    fn rejects_cross_origin_or_unsafe_stylesheets() {
        for href in [
            "https://cdn.example/x.css",
            "//cdn.example/x.css",
            "/\\cdn.example/x.css",
            "javascript:alert(1)",
            "style.css",
            "/x.css\" onload=\"alert(1)",
            "/x.css\n",
            "",
        ] {
            let head = PageHead {
                stylesheets: vec![href.into()],
                ..head()
            };
            assert!(
                matches!(document(&head, ""), Err(SiteError::InvalidHead(_))),
                "{href:?}"
            );
        }
    }

    #[test]
    fn rejects_unsafe_body_classes() {
        for class in ["", "a b", "x\"", "<x>", "é"] {
            let head = PageHead {
                body_classes: vec![class.into()],
                ..head()
            };
            assert!(
                matches!(document(&head, ""), Err(SiteError::InvalidHead(_))),
                "{class:?}"
            );
        }
    }
}
