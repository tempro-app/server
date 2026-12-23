//! Amounts of money.

use tempro_core::Price;

use crate::{Language, calling_code};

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
#[must_use]
pub fn price(price: &Price, language: Language, region: Option<&str>) -> String {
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
