//! What the region of a locale decides: how a price is written on the first
//! response and which calling code a local phone number gets.

use tempro_core::{Locale, Price};

use super::text::Language;

/// The region of a language tag: `ES` in `es-ES`, `TW` in `zh-Hant-TW`.
pub(super) fn region(locale: &Locale) -> Option<String> {
    let mut subtags = locale.as_str().split('-').skip(1);
    subtags
        .find(|tag| tag.len() == 2 && tag.bytes().all(|b| b.is_ascii_alphabetic()))
        .map(str::to_ascii_uppercase)
}

/// The calling code of a region and whether its local numbers start with a
/// zero that is dropped after the code.
pub(super) fn calling_code(region: &str) -> Option<(&'static str, bool)> {
    Some(match region {
        "AD" => ("376", false),
        "AE" => ("971", true),
        "AR" => ("54", true),
        "AT" => ("43", true),
        "AU" => ("61", true),
        "BE" => ("32", true),
        "BG" => ("359", true),
        "BO" => ("591", true),
        "BR" => ("55", true),
        "CA" | "DO" | "PR" | "US" => ("1", false),
        "CH" => ("41", true),
        "CL" => ("56", false),
        "CO" => ("57", false),
        "CR" => ("506", false),
        "CU" => ("53", true),
        "CY" => ("357", false),
        "CZ" => ("420", false),
        "DE" => ("49", true),
        "DK" => ("45", false),
        "EC" => ("593", true),
        "EE" => ("372", false),
        "ES" => ("34", false),
        "FI" => ("358", true),
        "FR" => ("33", true),
        "GB" => ("44", true),
        "GQ" => ("240", false),
        "GR" => ("30", false),
        "GT" => ("502", false),
        "HN" => ("504", false),
        "HR" => ("385", true),
        "IE" => ("353", true),
        "IL" => ("972", true),
        "IN" => ("91", true),
        "IS" => ("354", false),
        // The zero is part of the number.
        "IT" => ("39", false),
        "JP" => ("81", true),
        "KR" => ("82", true),
        "KW" => ("965", false),
        "LU" => ("352", false),
        "LV" => ("371", false),
        "MA" => ("212", true),
        "MT" => ("356", false),
        "MX" => ("52", false),
        "NI" => ("505", false),
        "NL" => ("31", true),
        "NO" => ("47", false),
        "NZ" => ("64", true),
        "PA" => ("507", false),
        "PE" => ("51", true),
        "PL" => ("48", false),
        "PT" => ("351", false),
        "PY" => ("595", true),
        "RO" => ("40", true),
        "SE" => ("46", true),
        "SI" => ("386", true),
        "SK" => ("421", true),
        "SV" => ("503", false),
        "TR" => ("90", true),
        "UA" => ("380", true),
        "UY" => ("598", true),
        "VE" => ("58", true),
        "ZA" => ("27", true),
        _ => return None,
    })
}

/// The decimals of a currency (ISO 4217).
fn decimals(currency: &str) -> usize {
    match currency {
        "BIF" | "CLP" | "DJF" | "GNF" | "ISK" | "JPY" | "KMF" | "KRW" | "PYG" | "RWF" | "UGX"
        | "UYI" | "VND" | "VUV" | "XAF" | "XOF" | "XPF" => 0,
        "BHD" | "IQD" | "JOD" | "KWD" | "LYD" | "OMR" | "TND" => 3,
        _ => 2,
    }
}

/// A price as `Intl.NumberFormat` writes it, for the usual languages and
/// currencies: the script shows the same text later.
pub(super) fn price(price: &Price, language: Language, region: Option<&str>) -> String {
    let code = price.currency.as_str();
    let decimals = decimals(code);
    let region = region.unwrap_or_default();
    let american = language == Language::Spanish
        && !matches!(region, "" | "ES" | "AD" | "GQ")
        && calling_code(region).is_some();
    let dot = language == Language::English
        || (american
            && matches!(
                region,
                "DO" | "GT" | "HN" | "MX" | "NI" | "PA" | "PE" | "PR" | "SV" | "US"
            ));
    let first = language == Language::English || american;

    let digits = format!("{:0>1$}", price.amount_minor, decimals + 1);
    let (whole, fraction) = digits.split_at(digits.len() - decimals);
    let (group, point) = if dot { (',', '.') } else { ('.', ',') };
    // Spanish in Europe separates thousands from five digits on.
    let mut amount = if first || whole.len() > 4 {
        grouped(whole, group)
    } else {
        whole.to_owned()
    };
    if !fraction.is_empty() {
        amount.push(point);
        amount.push_str(fraction);
    }
    let dollars = matches!(
        code,
        "ARS" | "AUD" | "CAD" | "CLP" | "COP" | "MXN" | "NZD" | "USD" | "UYU"
    );
    let symbol = match code {
        "EUR" => "€",
        "GBP" if language == Language::English => "£",
        "JPY" if language == Language::English => "¥",
        _ if dollars && code.starts_with(region) && !region.is_empty() => "$",
        "USD" if matches!(region, "EC" | "PA" | "PR" | "SV") => "$",
        "USD" => "US$",
        _ => code,
    };
    let spaced = symbol == code || (symbol == "$" && !dot && region != "CL");
    match (first, spaced) {
        (true, false) => format!("{symbol}{amount}"),
        (true, true) => format!("{symbol}\u{a0}{amount}"),
        (false, _) => format!("{amount}\u{a0}{symbol}"),
    }
}

fn grouped(digits: &str, separator: char) -> String {
    let mut text = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            text.push(separator);
        }
        text.push(digit);
    }
    text
}

#[cfg(test)]
mod tests {
    use tempro_core::Currency;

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
    fn prices_are_written_like_intl_does() {
        // Expected values from `Intl.NumberFormat` (Node 24).
        for (language, region, currency, amounts) in [
            (
                Language::Spanish,
                "ES",
                "EUR",
                ["0,05 €", "1500,00 €", "123.456,78 €"],
            ),
            (
                Language::Spanish,
                "",
                "USD",
                ["0,05 US$", "1500,00 US$", "123.456,78 US$"],
            ),
            (
                Language::Spanish,
                "MX",
                "MXN",
                ["$0.05", "$1,500.00", "$123,456.78"],
            ),
            (
                Language::Spanish,
                "AR",
                "ARS",
                ["$ 0,05", "$ 1.500,00", "$ 123.456,78"],
            ),
            (
                Language::Spanish,
                "CL",
                "CLP",
                ["$5", "$150.000", "$12.345.678"],
            ),
            (
                Language::English,
                "US",
                "USD",
                ["$0.05", "$1,500.00", "$123,456.78"],
            ),
            (
                Language::English,
                "GB",
                "USD",
                ["US$0.05", "US$1,500.00", "US$123,456.78"],
            ),
            (
                Language::English,
                "",
                "JPY",
                ["¥5", "¥150,000", "¥12,345,678"],
            ),
            (
                Language::English,
                "KW",
                "KWD",
                ["KWD 0.005", "KWD 150.000", "KWD 12,345.678"],
            ),
        ] {
            for (amount_minor, expected) in [5, 150_000, 12_345_678].into_iter().zip(amounts) {
                let currency = Currency::new(currency).expect("currency");
                let written = price(
                    &Price {
                        amount_minor,
                        currency,
                    },
                    language,
                    Some(region),
                );
                assert_eq!(written.replace('\u{a0}', " "), expected);
            }
        }
    }
}
