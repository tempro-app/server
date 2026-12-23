//! The two cookies of the panel: the session, and the mark of a browser that
//! signed in before.
//!
//! `__Host-` makes browsers refuse a cookie that is not `Secure`, has a
//! `Domain` or another `Path`, so neither a sibling domain nor somebody in the
//! middle of plain HTTP can plant one. `SameSite=Strict` is no nuisance here:
//! the panel is a page that asks for its data itself.

use axum::http::header::{COOKIE, SET_COOKIE};
use axum::http::{HeaderMap, HeaderName};
use axum::response::AppendHeaders;
use tempro_core::{DEVICE_TTL, DeviceToken, SESSION_MAX, SessionToken};

type SetCookies<const N: usize> = AppendHeaders<[(HeaderName, String); N]>;

/// How the cookies are named and protected.
#[derive(Debug, Clone, Copy)]
pub(super) struct Cookies {
    /// Without TLS on this very machine. Not every browser keeps `Secure`
    /// cookies there, so these have neither the attribute nor the prefix that
    /// needs it. The names differ: a server with TLS never reads them.
    local: bool,
}

const SESSION: &str = "tempro_session";
const DEVICE: &str = "tempro_device";

impl Cookies {
    pub(super) const fn new(local: bool) -> Self {
        Self { local }
    }

    pub(super) fn session(self, headers: &HeaderMap) -> Option<SessionToken> {
        SessionToken::parse(self.read(headers, SESSION)?)
    }

    pub(super) fn device(self, headers: &HeaderMap) -> Option<DeviceToken> {
        DeviceToken::parse(self.read(headers, DEVICE)?)
    }

    pub(super) fn signed_in(self, session: &SessionToken, device: &DeviceToken) -> SetCookies<2> {
        AppendHeaders([
            self.write(SESSION, &session.reveal(), SESSION_MAX.as_secs()),
            self.write(DEVICE, &device.reveal(), DEVICE_TTL.as_secs()),
        ])
    }

    /// The browser is still one that signed in before.
    pub(super) fn signed_out(self) -> SetCookies<1> {
        AppendHeaders([self.write(SESSION, "", 0)])
    }

    pub(super) fn signed_out_everywhere(self) -> SetCookies<2> {
        AppendHeaders([self.write(SESSION, "", 0), self.write(DEVICE, "", 0)])
    }

    const fn prefix(self) -> &'static str {
        if self.local { "" } else { "__Host-" }
    }

    fn read<'a>(self, headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
        headers
            .get_all(COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .flat_map(|value| value.split(';'))
            .filter_map(|pair| pair.trim().strip_prefix(self.prefix())?.split_once('='))
            .find_map(|(found, value)| (found == name).then_some(value))
    }

    fn write(self, name: &str, value: &str, seconds: i64) -> (HeaderName, String) {
        let (prefix, secure) = (self.prefix(), if self.local { "" } else { "; Secure" });
        let cookie = format!(
            "{prefix}{name}={value}; Path=/; Max-Age={seconds}; HttpOnly; SameSite=Strict{secure}"
        );
        (SET_COOKIE, cookie)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(cookies: &[&str]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for cookie in cookies {
            headers.append(COOKIE, cookie.parse().expect("header"));
        }
        headers
    }

    #[test]
    fn cookies_are_out_of_reach_of_scripts_and_other_sites() {
        let (session, device) = (
            SessionToken::from_random([0xaa; 32]),
            DeviceToken::from_random([0xbb; 32]),
        );
        let (a, b) = ("a".repeat(64), "b".repeat(64));
        let AppendHeaders([first, second]) = Cookies::new(false).signed_in(&session, &device);
        assert_eq!(
            first.1,
            format!(
                "__Host-tempro_session={a}; Path=/; Max-Age=2592000; HttpOnly; SameSite=Strict; \
                 Secure"
            )
        );
        assert_eq!(
            second.1,
            format!(
                "__Host-tempro_device={b}; Path=/; Max-Age=15552000; HttpOnly; SameSite=Strict; \
                 Secure"
            )
        );
        let AppendHeaders([local, _]) = Cookies::new(true).signed_in(&session, &device);
        assert_eq!(
            local.1,
            format!("tempro_session={a}; Path=/; Max-Age=2592000; HttpOnly; SameSite=Strict")
        );
    }

    #[test]
    fn signing_out_removes_them() {
        let AppendHeaders([session]) = Cookies::new(false).signed_out();
        assert!(
            session
                .1
                .starts_with("__Host-tempro_session=; Path=/; Max-Age=0;")
        );
        let AppendHeaders([session, device]) = Cookies::new(false).signed_out_everywhere();
        for (_, cookie) in [session, device] {
            assert!(cookie.contains("=; Path=/; Max-Age=0;"), "{cookie}");
        }
    }

    #[test]
    fn only_the_right_name_is_read() {
        let token = "0f".repeat(32);
        let secure = Cookies::new(false);
        for (cookies, found) in [
            (vec![format!("__Host-tempro_session={token}")], true),
            (
                vec![format!("a=b; __Host-tempro_session={token}; c=d")],
                true,
            ),
            (
                vec!["a=b".to_owned(), format!("__Host-tempro_session={token}")],
                true,
            ),
            (vec![format!("tempro_session={token}")], false),
            (vec![format!("x__Host-tempro_session={token}")], false),
            (vec![format!("__Host-tempro_device={token}")], false),
            (vec!["__Host-tempro_session=short".to_owned()], false),
            (vec!["__Host-tempro_session".to_owned()], false),
            (vec![], false),
        ] {
            let cookies: Vec<_> = cookies.iter().map(String::as_str).collect();
            let session = secure.session(&headers(&cookies));
            assert_eq!(session.is_some(), found, "{cookies:?}");
        }
        let local = headers(&[&format!("tempro_device={token}")]);
        assert!(Cookies::new(true).device(&local).is_some());
        assert!(secure.device(&local).is_none());
    }
}
