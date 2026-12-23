//! How tempro writes for the customers of a business.
//!
//! Languages, calling codes and prices are for its pages and its emails; dates
//! and times only for the emails, because the pages format them in the browser
//! with `Intl`. The expected values of the tests are those of `Intl`, so both
//! read alike.
//!
//! Two languages, Spanish and English, and the customs of the region of the
//! business.

#![warn(missing_docs)]

mod calling;
mod date;
mod price;

use tempro_core::Locale;

pub use calling::calling_code;
pub use date::{date, time};
pub use price::price;

/// A language customers are spoken to in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    /// English.
    English,
    /// Spanish.
    Spanish,
}

impl Language {
    /// Spanish for every Spanish locale, English for the others.
    #[must_use]
    pub fn of_business(locale: &Locale) -> Self {
        Self::of_tag(locale.as_str()).unwrap_or(Self::English)
    }

    /// The language of a tag such as `es-ES`, when it is one of the two.
    #[must_use]
    pub fn of_tag(tag: &str) -> Option<Self> {
        match tag.split('-').next()?.to_ascii_lowercase().as_str() {
            "es" => Some(Self::Spanish),
            "en" => Some(Self::English),
            _ => None,
        }
    }

    /// Its tag, for the `lang` attribute.
    #[must_use]
    pub const fn tag(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::Spanish => "es",
        }
    }
}

/// The region of a language tag: `ES` in `es-ES`, `TW` in `zh-Hant-TW`.
#[must_use]
pub fn region(locale: &Locale) -> Option<String> {
    let mut subtags = locale.as_str().split('-').skip(1);
    subtags
        .find(|tag| tag.len() == 2 && tag.bytes().all(|b| b.is_ascii_alphabetic()))
        .map(str::to_ascii_uppercase)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regions_are_the_two_letter_subtag() {
        for (tag, expected) in [
            ("es-ES", Some("ES")),
            ("es-mx", Some("MX")),
            ("zh-Hant-TW", Some("TW")),
            ("es", None),
            ("en-1", None),
            ("es-419", None),
        ] {
            let locale = Locale::new(tag).expect("locale");
            assert_eq!(region(&locale).as_deref(), expected, "{tag}");
        }
    }

    #[test]
    fn only_spanish_locales_are_spoken_to_in_spanish() {
        for (tag, expected, written) in [
            ("es", Language::Spanish, "es"),
            ("ES-mx", Language::Spanish, "es"),
            ("en-GB", Language::English, "en"),
            ("est-EE", Language::English, "en"),
            ("ca-ES", Language::English, "en"),
        ] {
            let locale = Locale::new(tag).expect("locale");
            assert_eq!(Language::of_business(&locale), expected, "{tag}");
            assert_eq!(expected.tag(), written);
        }
        assert_eq!(Language::of_tag("ca"), None);
    }
}
