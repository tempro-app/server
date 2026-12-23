//! What the templates (`templates/*.html`) show. Askama escapes every value;
//! the only one it does not is [`Embedded`], which escapes itself.

use std::fmt;

use askama::Template;
use axum::http::StatusCode;
use serde::Serialize;
use serde_json::Value;
use tempro_core::Business;
use tempro_locale::{Language, calling_code, price, region};

use super::assets;
use super::text::{Text, script_text, text};
use crate::business::dto::BusinessDto;
use crate::protection::SiteKey;

/// JSON inside a `<script>` block: it cannot end the block or start another
/// element, whatever the names in it.
struct Embedded(String);

impl Embedded {
    fn new(value: &impl Serialize) -> Result<Self, serde_json::Error> {
        let json = serde_json::to_string(value)?;
        let mut escaped = String::with_capacity(json.len());
        for c in json.chars() {
            // Outside a string none of them is JSON, so these are the same
            // text to a JSON parser.
            match c {
                '<' => escaped.push_str("\\u003c"),
                '>' => escaped.push_str("\\u003e"),
                '&' => escaped.push_str("\\u0026"),
                '\u{2028}' => escaped.push_str("\\u2028"),
                '\u{2029}' => escaped.push_str("\\u2029"),
                c => escaped.push(c),
            }
        }
        Ok(Self(escaped))
    }
}

impl fmt::Display for Embedded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The data of the script: the business as the API shows it, and how to talk
/// to its customers.
#[derive(Serialize)]
struct Data<'a> {
    #[serde(flatten)]
    business: BusinessDto,
    language: &'static str,
    /// The language of the page with the region of the business, for `Intl`.
    format_locale: String,
    /// For phone numbers without a country code, when the region is known.
    calling_code: Option<&'static str>,
    drops_zero: bool,
    site_key: Option<&'a str>,
    text: Value,
}

struct ServiceRow {
    id: String,
    name: String,
    duration: String,
    price: String,
}

/// A business as both pages show it.
pub(super) struct Shop {
    language: Language,
    slug: String,
    name: String,
    services: Vec<ServiceRow>,
    /// The professionals, as one text.
    team: String,
    /// Whether there is a use for the address of the customer.
    emails: bool,
    verified: bool,
    data: Embedded,
}

impl Shop {
    pub(super) fn new(
        business: &Business,
        emails: bool,
        site_key: Option<&SiteKey>,
    ) -> Result<Self, serde_json::Error> {
        let settings = &business.settings;
        let language = Language::of_business(&settings.locale);
        let region = region(&settings.locale);
        let region = region.as_deref();
        let services = business
            .active_services()
            .filter(|service| !business.performers(service.id, None).is_empty())
            .map(|service| ServiceRow {
                id: service.id.as_uuid().to_string(),
                name: service.name.as_str().to_owned(),
                duration: duration(service.timing.duration().as_mins()),
                price: price(&business.booked(service).price, language, region),
            })
            .collect();
        let team: Vec<&str> = business
            .active_staff()
            .map(|member| member.professional.name.as_str())
            .collect();
        let code = region.and_then(calling_code);
        let tag = language.tag();
        let data = Embedded::new(&Data {
            business: BusinessDto::new(business),
            language: tag,
            format_locale: region.map_or(tag.to_owned(), |region| format!("{tag}-{region}")),
            calling_code: code.map(|(code, _)| code),
            drops_zero: code.is_some_and(|(_, drops_zero)| drops_zero),
            site_key: site_key.map(SiteKey::as_str),
            text: serde_json::from_str(script_text(language))?,
        })?;
        Ok(Self {
            language,
            slug: settings.slug.as_str().to_owned(),
            name: settings.name.as_str().to_owned(),
            services,
            team: team.join(", "),
            emails,
            verified: site_key.is_some(),
            data,
        })
    }

    fn service_names(&self) -> String {
        let names: Vec<&str> = self.services.iter().map(|s| &*s.name).collect();
        names.join(", ")
    }
}

/// `1 h 15 min`, the same in both languages.
fn duration(minutes: i64) -> String {
    match (minutes / 60, minutes % 60) {
        (0, minutes) => format!("{minutes} min"),
        (hours, 0) => format!("{hours} h"),
        (hours, minutes) => format!("{hours} h {minutes} min"),
    }
}

#[derive(Template)]
#[template(path = "book.html")]
pub(super) struct BookPage {
    language: Language,
    t: &'static Text,
    shop: Shop,
}

impl BookPage {
    pub(super) fn new(shop: Shop) -> Self {
        Self {
            language: shop.language,
            t: text(shop.language),
            shop,
        }
    }
}

#[derive(Template)]
#[template(path = "manage.html")]
pub(super) struct ManagePage {
    language: Language,
    t: &'static Text,
    shop: Shop,
}

impl ManagePage {
    pub(super) fn new(shop: Shop) -> Self {
        Self {
            language: shop.language,
            t: text(shop.language),
            shop,
        }
    }
}

#[derive(Template)]
#[template(path = "error.html")]
pub(super) struct ErrorPage {
    language: Language,
    t: &'static Text,
    title: &'static str,
    hint: &'static str,
    retry: bool,
}

impl ErrorPage {
    pub(super) fn new(status: StatusCode, language: Language) -> Self {
        let t = text(language);
        let missing = [StatusCode::NOT_FOUND, StatusCode::METHOD_NOT_ALLOWED].contains(&status);
        let (title, hint) = match status {
            _ if missing => (t.missing_title, t.missing_hint),
            StatusCode::TOO_MANY_REQUESTS => (t.busy_title, t.busy_hint),
            _ => (t.failed_title, t.failed_hint),
        };
        Self {
            language,
            t,
            title,
            hint,
            retry: !missing,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn embedded_json_is_the_same_data_without_markup() {
        let value = json!({ "a": "</script><!--&\u{2028}\u{2029}\"\\" });
        let embedded = Embedded::new(&value).expect("JSON").to_string();
        assert!(!embedded.contains(['<', '>', '&', '\u{2028}', '\u{2029}']));
        let read: Value = serde_json::from_str(&embedded).expect("JSON");
        assert_eq!(read, value);
    }

    #[test]
    fn durations_use_hours_from_one_on() {
        for (minutes, text) in [(20, "20 min"), (60, "1 h"), (135, "2 h 15 min")] {
            assert_eq!(duration(minutes), text);
        }
    }
}
