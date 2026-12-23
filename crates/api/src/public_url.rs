//! The address visitors open this server at, for what is printed or sent.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use axum::http::Uri;
use tempro_core::{BookingLinks, ManageToken, Slug};

/// The public address of the server: scheme, host and optional port, without
/// a slash at the end. It is only ever configured, never taken from a request:
/// whoever sends the `Host` header would decide what gets printed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicUrl(String);

/// A text that cannot be a public address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error(
    "a public address is http:// or https://, a host name or IP address and an optional port, \
     such as https://book.example, with nothing after it"
)]
pub struct InvalidPublicUrl;

impl PublicUrl {
    /// Checks and normalizes an address.
    ///
    /// # Errors
    /// [`InvalidPublicUrl`].
    pub fn parse(raw: &str) -> Result<Self, InvalidPublicUrl> {
        Self::normalized(&raw.to_ascii_lowercase()).ok_or(InvalidPublicUrl)
    }

    fn normalized(raw: &str) -> Option<Self> {
        let uri: Uri = raw.parse().ok()?;
        let scheme = uri.scheme_str().filter(|s| ["http", "https"].contains(s))?;
        let authority = uri.authority()?;
        let base = format!("{scheme}://{authority}");
        // Compared with the text because `Uri` drops a fragment silently.
        if raw.strip_suffix('/').unwrap_or(raw) != base {
            return None;
        }
        let host = authority.host();
        // Does not start with the host when there is user information.
        let port = authority.as_str().strip_prefix(host)?;
        (is_host(host) && (port.is_empty() || is_port(port))).then_some(Self(base))
    }
}

impl PublicUrl {
    /// What a browser sends in `Origin` from a page of this server: without
    /// the port when it is the usual one.
    pub(crate) fn origin(&self) -> &str {
        let usual = if self.is_https() { ":443" } else { ":80" };
        self.0.strip_suffix(usual).unwrap_or(&self.0)
    }

    /// Whether the address is that of a server on this very machine without
    /// TLS, as while developing.
    #[must_use]
    pub fn is_local_http(&self) -> bool {
        let Some(authority) = self.0.strip_prefix("http://") else {
            return false;
        };
        let host = match authority.rsplit_once(':') {
            Some((host, port)) if !port.ends_with(']') => host,
            _ => authority,
        };
        let address = host.trim_start_matches('[').trim_end_matches(']');
        host == "localhost"
            || address
                .parse()
                .is_ok_and(|address: IpAddr| address.is_loopback())
    }

    /// Whether browsers reach the server with TLS.
    #[must_use]
    pub fn is_https(&self) -> bool {
        self.0.starts_with("https://")
    }
}

impl BookingLinks for PublicUrl {
    fn booking_page(&self, slug: &Slug) -> String {
        format!("{}/b/{}", self.0, slug.as_str())
    }

    /// The token goes in the fragment, which browsers never send.
    fn manage_page(&self, slug: &Slug, token: &ManageToken) -> String {
        format!("{}/booking#{}", self.booking_page(slug), token.reveal())
    }
}

/// A colon and a number from 1 to 65535.
fn is_port(text: &str) -> bool {
    text.strip_prefix(':')
        .filter(|digits| digits.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|digits| digits.parse::<u16>().ok())
        .is_some_and(|port| port > 0)
}

/// Stricter than `Uri`, which accepts hosts that no browser opens.
fn is_host(host: &str) -> bool {
    if let Some(address) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        return address.parse::<Ipv6Addr>().is_ok();
    }
    let is_label = |label: &str| {
        (1..=63).contains(&label.len())
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    // Browsers read a name that ends in a number as an IPv4 address.
    let last = host.rsplit('.').next().unwrap_or(host);
    let numeric = last.bytes().all(|b| b.is_ascii_digit());
    host.len() <= 253
        && host.split('.').all(is_label)
        && (!numeric || host.parse::<Ipv4Addr>().is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_a_scheme_a_host_and_a_port() {
        for (raw, expected) in [
            ("https://book.example", "https://book.example"),
            ("https://book.example/", "https://book.example"),
            ("HTTPS://Book.Example", "https://book.example"),
            (
                "https://xn--peluquera-j5a.example",
                "https://xn--peluquera-j5a.example",
            ),
            ("https://book.example:8443/", "https://book.example:8443"),
            ("http://localhost:8080", "http://localhost:8080"),
            ("http://192.168.1.20:8080", "http://192.168.1.20:8080"),
            ("http://[::1]:8080/", "http://[::1]:8080"),
        ] {
            let url = PublicUrl::parse(raw).expect(raw);
            assert_eq!(url.0, expected);
        }
    }

    #[test]
    fn origins_are_written_as_browsers_do() {
        for (raw, origin) in [
            ("https://book.example:443/", "https://book.example"),
            ("https://book.example:80", "https://book.example:80"),
            ("http://book.example:80", "http://book.example"),
            ("http://localhost:8080", "http://localhost:8080"),
        ] {
            assert_eq!(PublicUrl::parse(raw).expect(raw).origin(), origin);
        }
    }

    #[test]
    fn only_this_machine_is_local() {
        for (raw, local) in [
            ("http://localhost:8080", true),
            ("http://localhost", true),
            ("http://127.0.0.1:8080", true),
            ("http://127.0.0.1", true),
            ("http://[::1]:8080", true),
            ("http://[::1]", true),
            ("https://localhost:8443", false),
            ("http://192.168.1.20:8080", false),
            ("http://localhost.example", false),
            ("http://book.example", false),
        ] {
            let url = PublicUrl::parse(raw).expect(raw);
            assert_eq!(url.is_local_http(), local, "{raw}");
        }
    }

    #[test]
    fn links_lead_to_the_pages_of_the_business() {
        let url = PublicUrl::parse("https://book.example:8443/").expect("url");
        let slug = Slug::new("luna").expect("slug");
        let page = "https://book.example:8443/b/luna";
        assert_eq!(url.booking_page(&slug), page);
        let token = ManageToken::from_random([7; 32]);
        let expected = format!("{page}/booking#{}", token.reveal());
        assert_eq!(url.manage_page(&slug, &token), expected);
    }

    #[test]
    fn anything_else_is_refused() {
        let long = format!("https://{}example", "a.".repeat(130));
        for raw in [
            "",
            "/",
            "book.example",
            "//book.example",
            "book.example:443",
            "ftp://book.example",
            "javascript:alert(1)",
            "https:book.example",
            "https:/book.example",
            "https://",
            "https:///",
            "https://:8080",
            "https://book.example//",
            "https://book.example/shop",
            "https://book.example/b/",
            "https://book.example?",
            "https://book.example/?a=b",
            "https://book.example#",
            "https://book.example/#top",
            "https://ana@book.example",
            "https://ana:secret@book.example",
            "https://@book.example",
            "https://book.example:",
            "https://book.example:0",
            "https://book.example:+80",
            "https://book.example:65536",
            "https://book.example:port",
            " https://book.example",
            "https://book.example ",
            "https://book .example",
            "https://book.example\n",
            "https://book..example",
            "https://.example",
            "https://book.example.",
            "https://-book.example",
            "https://book_.example",
            "https://book,example",
            "https://book&example",
            "https://book%2eexample",
            "https://*.example",
            "https://peluquería.example",
            "https://192.168.1.300",
            "https://192.168.1",
            "https://[::1",
            "https://[book]",
            "https://::1",
            "https://a.example,https://b.example",
            &long,
        ] {
            assert_eq!(PublicUrl::parse(raw), Err(InvalidPublicUrl), "{raw:?}");
        }
    }
}
