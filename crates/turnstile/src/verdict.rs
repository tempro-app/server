//! What a siteverify reply means. Pure: no network here.

use serde::Deserialize;
use tempro_core::VerificationError;

/// The action the widget of the booking page must declare.
pub(crate) const ACTION: &str = "booking";

/// The reply of siteverify. Fields nobody uses are ignored.
#[derive(Deserialize)]
pub(crate) struct Reply {
    success: bool,
    hostname: Option<String>,
    action: Option<String>,
    #[serde(default, rename = "error-codes")]
    error_codes: Vec<String>,
}

/// An entry of the expected hostnames that no reply could ever match.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "{0:?} is not a bare host name such as book.example: leave out scheme, port, path and \
     wildcards, and write international names in punycode (xn--...)"
)]
pub struct InvalidHostname(String);

/// The sites whose tokens are good. Empty: any the widget allows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hostnames(Vec<String>);

impl Hostnames {
    /// Reads bare host names, in upper or lower case.
    ///
    /// # Errors
    /// [`InvalidHostname`] for the first entry that is something else.
    pub fn parse<'a>(entries: impl IntoIterator<Item = &'a str>) -> Result<Self, InvalidHostname> {
        let checked = entries.into_iter().map(|entry| {
            if entry.len() <= 253 && entry.split('.').all(is_label) {
                Ok(entry.to_owned())
            } else {
                Err(InvalidHostname(entry.to_owned()))
            }
        });
        checked.collect::<Result<_, _>>().map(Self)
    }

    fn accept(&self, hostname: &str) -> bool {
        self.0.is_empty() || self.0.iter().any(|h| h.eq_ignore_ascii_case(hostname))
    }
}

fn is_label(label: &str) -> bool {
    (1..=63).contains(&label.len())
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// What a good token was not obtained for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Check {
    Hostname,
    Action,
}

/// Why an attempt did not verify the request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Failure {
    /// The token is not good.
    Rejected,
    /// The token is good, but for something else. Either an abuse or a wrong
    /// configuration of ours. `received` is safe to log.
    Mismatch { check: Check, received: String },
    /// Cloudflare had a problem of its own: worth one more attempt.
    Transient(String),
    /// Our secret or our request is wrong: repeating it changes nothing.
    Misconfigured(String),
}

impl From<Failure> for VerificationError {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Rejected | Failure::Mismatch { .. } => Self::Rejected,
            Failure::Transient(_) | Failure::Misconfigured(_) => Self::Unavailable,
        }
    }
}

/// Judges `reply`.
pub(crate) fn judge(reply: &Reply, hostnames: &Hostnames) -> Result<(), Failure> {
    if !reply.success {
        return Err(refusal(&reply.error_codes));
    }
    let hostname = reply.hostname.as_deref().unwrap_or_default();
    if !hostnames.accept(hostname) {
        return Err(mismatch(Check::Hostname, hostname));
    }
    // The test keys of Cloudflare send no action.
    let action = reply.action.as_deref().unwrap_or_default();
    if action.is_empty() || action == ACTION {
        Ok(())
    } else {
        Err(mismatch(Check::Action, action))
    }
}

/// `received` comes from outside: it is shortened, and only what names are
/// made of is kept.
fn mismatch(check: Check, received: &str) -> Failure {
    let safe = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_');
    let received = received.chars().take(64);
    let received = received.map(|c| if safe(c) { c } else { '?' }).collect();
    Failure::Mismatch { check, received }
}

/// Problems of ours come first: with a wrong secret nothing is known about
/// the token.
fn refusal(codes: &[String]) -> Failure {
    let is_token_problem = |code: &String| {
        matches!(
            code.as_str(),
            "missing-input-response" | "invalid-input-response" | "timeout-or-duplicate"
        )
    };
    let is_transient = |code: &String| code == "internal-error";
    if let Some(code) = codes
        .iter()
        .find(|code| !is_token_problem(code) && !is_transient(code))
    {
        return Failure::Misconfigured(printable(code));
    }
    if codes.iter().any(is_transient) {
        return Failure::Transient("internal-error".to_owned());
    }
    if codes.is_empty() {
        return Failure::Misconfigured("no error code".to_owned());
    }
    Failure::Rejected
}

/// `code` if it looks like one: a reply is never copied to the logs as is.
fn printable(code: &str) -> String {
    let looks_like_a_code =
        code.len() <= 40 && code.bytes().all(|b| b.is_ascii_lowercase() || b == b'-');
    if looks_like_a_code {
        code.to_owned()
    } else {
        "unknown error code".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verdict(reply: &str, hostnames: &[&str]) -> Result<(), Failure> {
        let hostnames = Hostnames::parse(hostnames.iter().copied()).expect("hostnames");
        judge(&serde_json::from_str(reply).expect("reply"), &hostnames)
    }

    #[test]
    fn a_success_needs_the_expected_hostname_and_action() {
        let full = r#"{"success":true,"hostname":"Book.example","action":"booking","error-codes":[],"cdata":""}"#;
        assert_eq!(verdict(full, &[]), Ok(()));
        assert_eq!(verdict(full, &["other.example", "book.example"]), Ok(()));
        let elsewhere = wrong(Check::Hostname, "Book.example");
        assert_eq!(verdict(full, &["other.example"]), elsewhere);

        // Like the test keys: no action.
        assert_eq!(verdict(r#"{"success":true}"#, &[]), Ok(()));
        assert_eq!(verdict(r#"{"success":true,"action":""}"#, &[]), Ok(()));
        for action in ["login", "Booking"] {
            let reply = format!(r#"{{"success":true,"action":"{action}"}}"#);
            assert_eq!(verdict(&reply, &[]), wrong(Check::Action, action));
        }
        // A hostname was expected and none came.
        let nameless = verdict(r#"{"success":true}"#, &["book.example"]);
        assert_eq!(nameless, wrong(Check::Hostname, ""));
    }

    fn wrong(check: Check, received: &str) -> Result<(), Failure> {
        let received = received.to_owned();
        Err(Failure::Mismatch { check, received })
    }

    #[test]
    fn a_mismatch_quotes_a_safe_and_short_text() {
        let odd = format!(
            r#"{{"success":true,"action":"a_1-b.c\n\u001b é{}"}}"#,
            "x".repeat(99)
        );
        let expected = format!("a_1-b.c????{}", "x".repeat(53));
        assert_eq!(expected.len(), 64);
        assert_eq!(verdict(&odd, &[]), wrong(Check::Action, &expected));
    }

    #[test]
    fn hostnames_are_bare() {
        let good = [
            "book.example",
            "LOCALHOST",
            "xn--mnchen-3ya.example",
            "127.0.0.1",
        ];
        let parsed = Hostnames::parse(good).expect("valid");
        assert_eq!(parsed.0, good);
        assert_eq!(
            Hostnames::parse([&*"a".repeat(63)]).map(|h| h.0.len()),
            Ok(1)
        );
        let long = "a.".repeat(127);
        assert!(Hostnames::parse([&long[..253]]).is_ok());
        for bad in [
            "",
            "https://book.example",
            "book.example:443",
            "book.example/",
            "*.example",
            "book example",
            "book.example.",
            ".example",
            "-book.example",
            "book-.example",
            "münchen.example",
            &"a".repeat(64),
            &format!("{long}a"),
        ] {
            let error = Hostnames::parse(["book.example", bad]);
            assert_eq!(error, Err(InvalidHostname(bad.to_owned())));
        }
    }

    fn failure(codes: &str) -> Failure {
        let reply = format!(r#"{{"success":false,"error-codes":[{codes}]}}"#);
        verdict(&reply, &[]).expect_err("not a success")
    }

    #[test]
    fn token_problems_are_the_customers() {
        for code in [
            r#""missing-input-response""#,
            r#""invalid-input-response""#,
            r#""timeout-or-duplicate""#,
        ] {
            assert_eq!(failure(code), Failure::Rejected, "{code}");
        }
    }

    #[test]
    fn our_problems_are_never_blamed_on_the_customer() {
        for code in [
            "missing-input-secret",
            "invalid-input-secret",
            "bad-request",
        ] {
            let expected = Failure::Misconfigured(code.to_owned());
            assert_eq!(failure(&format!("\"{code}\"")), expected);
            // Whatever comes with it, and in any order.
            let both = format!("\"invalid-input-response\",\"internal-error\",\"{code}\"");
            assert_eq!(failure(&both), expected);
        }
        let mixed = failure(r#""invalid-input-response","internal-error""#);
        assert_eq!(mixed, Failure::Transient("internal-error".into()));
    }

    #[test]
    fn what_is_not_understood_fails_closed_and_is_not_copied() {
        assert_eq!(failure(""), Failure::Misconfigured("no error code".into()));
        let new = failure(r#""invalid-widget-id""#);
        assert_eq!(new, Failure::Misconfigured("invalid-widget-id".into()));
        for odd in [
            "\"SECRET 1x00\"".to_owned(),
            format!("\"{}\"", "a".repeat(41)),
        ] {
            let expected = Failure::Misconfigured("unknown error code".into());
            assert_eq!(failure(&odd), expected);
        }
    }

    #[test]
    fn only_a_bad_token_is_a_rejection() {
        let rejected = VerificationError::from(Failure::Rejected);
        assert_eq!(rejected, VerificationError::Rejected);
        let elsewhere = wrong(Check::Action, "x").map_err(VerificationError::from);
        assert_eq!(elsewhere, Err(VerificationError::Rejected));
        for failure in [
            Failure::Transient("x".into()),
            Failure::Misconfigured("x".into()),
        ] {
            let error = VerificationError::from(failure);
            assert_eq!(error, VerificationError::Unavailable);
        }
    }
}
