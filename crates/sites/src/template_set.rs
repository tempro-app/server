//! In-memory sets of templates.

use std::collections::BTreeMap;

use crate::SiteError;

/// Maximum length of a template name, in bytes.
pub const MAX_TEMPLATE_NAME_LEN: usize = 128;

/// The templates of one business site template, keyed by relative name
/// (`layouts/base.html`, `sections/hero.html`, ...).
///
/// The set is the only place a template can be loaded from: the renderer has
/// no filesystem loader, so names are plain keys and never paths on disk.
#[derive(Debug, Clone, Default)]
pub struct TemplateSet {
    templates: BTreeMap<String, String>,
}

impl TemplateSet {
    /// Creates an empty set.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds a set from `(name, source)` pairs.
    ///
    /// # Errors
    ///
    /// Fails on the first invalid or duplicate name.
    pub fn from_sources<I, N, S>(sources: I) -> Result<Self, SiteError>
    where
        I: IntoIterator<Item = (N, S)>,
        N: Into<String>,
        S: Into<String>,
    {
        let mut set = Self::new();
        for (name, source) in sources {
            set.insert(name, source)?;
        }
        Ok(set)
    }

    /// Adds a template.
    ///
    /// # Errors
    ///
    /// Fails when the name is invalid (see [`validate_name`]) or already used.
    pub fn insert(
        &mut self,
        name: impl Into<String>,
        source: impl Into<String>,
    ) -> Result<(), SiteError> {
        let name = name.into();
        validate_name(&name)?;
        if self.templates.contains_key(&name) {
            return Err(SiteError::DuplicateTemplate(name));
        }
        self.templates.insert(name, source.into());
        Ok(())
    }

    /// Number of templates in the set.
    #[must_use]
    pub fn len(&self) -> usize {
        self.templates.len()
    }

    /// Whether the set has no templates.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.templates.is_empty()
    }

    pub(crate) fn into_sources(self) -> impl Iterator<Item = (String, String)> {
        self.templates.into_iter()
    }
}

/// Checks that a template name is a relative path made of safe segments.
///
/// A valid name has at most [`MAX_TEMPLATE_NAME_LEN`] bytes and is made of
/// `/`-separated segments of ASCII letters, digits, `.`, `_` and `-`. Empty,
/// `.` and `..` segments are rejected, which also rules out absolute names,
/// backslashes, drive letters and anything that could escape the set.
pub(crate) fn validate_name(name: &str) -> Result<(), SiteError> {
    let valid_segment = |segment: &str| {
        !segment.is_empty()
            && segment != "."
            && segment != ".."
            && segment
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    };
    if name.len() <= MAX_TEMPLATE_NAME_LEN && name.split('/').all(valid_segment) {
        Ok(())
    } else {
        Err(SiteError::InvalidTemplateName(name.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_relative_names() {
        for name in [
            "layouts/base.html",
            "sections/hero.html",
            "page.html",
            "a-b_c.1/d.html",
        ] {
            assert!(validate_name(name).is_ok(), "{name}");
        }
    }

    #[test]
    fn rejects_unsafe_names() {
        let too_long = "a".repeat(MAX_TEMPLATE_NAME_LEN + 1);
        for name in [
            "",
            "/etc/passwd",
            "../secret.html",
            "sections/../../etc/passwd",
            "sections/./hero.html",
            "sections//hero.html",
            "sections/",
            "..\\secret.html",
            "sections\\hero.html",
            "C:/Windows/win.ini",
            "c:secret",
            "sections/hero.html\0",
            "sections/he ro.html",
            "sections/héro.html",
            too_long.as_str(),
        ] {
            assert!(
                matches!(validate_name(name), Err(SiteError::InvalidTemplateName(_))),
                "{name:?}"
            );
        }
    }

    #[test]
    fn insert_rejects_invalid_and_duplicate_names() {
        let mut set = TemplateSet::new();
        assert!(set.is_empty());
        set.insert("page.html", "x").unwrap();
        assert_eq!(set.len(), 1);
        assert!(matches!(
            set.insert("page.html", "y"),
            Err(SiteError::DuplicateTemplate(_))
        ));
        assert!(matches!(
            set.insert("../page.html", "y"),
            Err(SiteError::InvalidTemplateName(_))
        ));
        assert!(matches!(
            TemplateSet::from_sources([("/abs.html", "x")]),
            Err(SiteError::InvalidTemplateName(_))
        ));
    }
}
