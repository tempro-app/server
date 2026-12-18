//! Theme stylesheet generated from validated template options.
//!
//! Templates may not use inline `style` attributes or `<style>` elements (the
//! sanitizer strips them and the CSP forbids them). Option values that affect
//! the look, such as colors, are instead served as CSS custom properties in a
//! stylesheet generated here from validated values only.

use crate::SiteError;

/// Builds a `:root { --name: #rrggbb; }` stylesheet.
///
/// Each property name must match `[a-z][a-z0-9-]{0,31}` (without the leading
/// `--`) and each value must be a `#RRGGBB` color, so nothing a business types
/// can break out of the declaration.
///
/// # Errors
///
/// Returns [`SiteError::InvalidTheme`] for the first invalid name or value.
pub fn theme_css(properties: &[(&str, &str)]) -> Result<String, SiteError> {
    let mut css = String::from(":root {\n");
    for &(name, value) in properties {
        if !is_property_name(name) {
            return Err(SiteError::InvalidTheme(name.to_owned()));
        }
        if !is_hex_color(value) {
            return Err(SiteError::InvalidTheme(value.to_owned()));
        }
        css.push_str("  --");
        css.push_str(name);
        css.push_str(": ");
        css.push_str(value);
        css.push_str(";\n");
    }
    css.push_str("}\n");
    Ok(css)
}

fn is_property_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    name.len() <= 32
        && bytes.next().is_some_and(|b| b.is_ascii_lowercase())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn is_hex_color(value: &str) -> bool {
    value.len() == 7
        && value.starts_with('#')
        && value.bytes().skip(1).all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_custom_properties() {
        let css = theme_css(&[("accent", "#b08d57"), ("background", "#141414")]).unwrap();
        assert_eq!(
            css,
            ":root {\n  --accent: #b08d57;\n  --background: #141414;\n}\n"
        );
    }

    #[test]
    fn rejects_invalid_names_and_values() {
        for (name, value) in [
            ("accent", "red"),
            ("accent", "#b08d5"),
            ("accent", "#b08d57;}body{x:y"),
            ("accent", "#gggggg"),
            ("accent", "url(https://evil.example/)"),
            ("Accent", "#b08d57"),
            ("1accent", "#b08d57"),
            ("", "#b08d57"),
            ("ac;cent", "#b08d57"),
            ("a-very-long-property-name-that-is-too-long", "#b08d57"),
        ] {
            assert!(
                matches!(theme_css(&[(name, value)]), Err(SiteError::InvalidTheme(_))),
                "{name}: {value}"
            );
        }
    }
}
