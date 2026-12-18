//! HTTP response headers for business sites.

/// Content-Security-Policy sent with every business site response.
///
/// * No `script-src`: `default-src 'none'` forbids every script.
/// * Styles, fonts and images only from the tempro server itself (no inline
///   styles, no CDNs, no trackers, no `data:` images).
/// * `base-uri`, `form-action` and `frame-ancestors` are not covered by
///   `default-src`, so they are locked down explicitly.
pub const CONTENT_SECURITY_POLICY: &str = "default-src 'none'; img-src 'self'; style-src 'self'; \
     font-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// Headers (lower-case name, value) the HTTP adapter sets on every business
/// site response.
pub const SECURITY_HEADERS: [(&str, &str); 6] = [
    ("content-security-policy", CONTENT_SECURITY_POLICY),
    ("x-content-type-options", "nosniff"),
    ("referrer-policy", "same-origin"),
    ("x-frame-options", "DENY"),
    ("cross-origin-opener-policy", "same-origin"),
    ("cross-origin-resource-policy", "same-origin"),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn directives() -> Vec<&'static str> {
        CONTENT_SECURITY_POLICY.split(';').map(str::trim).collect()
    }

    #[test]
    fn csp_blocks_scripts_and_third_party_resources() {
        let directives = directives();
        for expected in [
            "default-src 'none'",
            "img-src 'self'",
            "style-src 'self'",
            "font-src 'self'",
            "base-uri 'none'",
            "form-action 'none'",
            "frame-ancestors 'none'",
        ] {
            assert!(directives.contains(&expected), "missing {expected}");
        }
        assert!(!CONTENT_SECURITY_POLICY.contains("unsafe"));
        assert!(!CONTENT_SECURITY_POLICY.contains("script-src"));
        assert!(!CONTENT_SECURITY_POLICY.contains("data:"));
    }

    #[test]
    fn security_headers_are_complete_and_ascii() {
        let names: Vec<&str> = SECURITY_HEADERS.iter().map(|(name, _)| *name).collect();
        for expected in [
            "content-security-policy",
            "x-content-type-options",
            "referrer-policy",
            "x-frame-options",
            "cross-origin-opener-policy",
            "cross-origin-resource-policy",
        ] {
            assert!(names.contains(&expected), "missing {expected}");
        }
        let value = |name: &str| {
            SECURITY_HEADERS
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| *v)
        };
        assert_eq!(value("x-content-type-options"), Some("nosniff"));
        assert_eq!(value("referrer-policy"), Some("same-origin"));
        assert_eq!(value("x-frame-options"), Some("DENY"));
        for (name, value) in SECURITY_HEADERS {
            assert!(name.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'));
            assert!(value.bytes().all(|b| (0x20..0x7f).contains(&b)));
        }
    }
}
