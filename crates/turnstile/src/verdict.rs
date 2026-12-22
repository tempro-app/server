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

/// Why an attempt did not verify the request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Failure {
    /// The token is not good.
    Rejected,
    /// Cloudflare had a problem of its own: worth one more attempt.
    Transient(&'static str),
    /// Our secret or our request is wrong: repeating it changes nothing.
    Misconfigured(String),
}

impl From<Failure> for VerificationError {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Rejected => Self::Rejected,
            Failure::Transient(_) | Failure::Misconfigured(_) => Self::Unavailable,
        }
    }
}

/// Judges `reply`. An empty `hostnames` accepts any.
pub(crate) fn judge(reply: &Reply, hostnames: &[String]) -> Result<(), Failure> {
    if !reply.success {
        return Err(refusal(&reply.error_codes));
    }
    let hostname = reply.hostname.as_deref().unwrap_or_default();
    let expected =
        hostnames.is_empty() || hostnames.iter().any(|h| h.eq_ignore_ascii_case(hostname));
    // The test keys of Cloudflare send no action.
    let action = reply.action.as_deref().unwrap_or_default();
    if expected && (action.is_empty() || action == ACTION) {
        Ok(())
    } else {
        Err(Failure::Rejected)
    }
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
        return Failure::Transient("internal-error");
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
        let hostnames: Vec<String> = hostnames.iter().map(|h| (*h).to_owned()).collect();
        judge(&serde_json::from_str(reply).expect("reply"), &hostnames)
    }

    #[test]
    fn a_success_needs_the_expected_hostname_and_action() {
        let full = r#"{"success":true,"hostname":"Book.example","action":"booking","error-codes":[],"cdata":""}"#;
        assert_eq!(verdict(full, &[]), Ok(()));
        assert_eq!(verdict(full, &["other.example", "book.example"]), Ok(()));
        assert_eq!(verdict(full, &["other.example"]), Err(Failure::Rejected));

        // Like the test keys: no action.
        assert_eq!(verdict(r#"{"success":true}"#, &[]), Ok(()));
        assert_eq!(verdict(r#"{"success":true,"action":""}"#, &[]), Ok(()));
        for reply in [
            r#"{"success":true,"action":"login"}"#,
            r#"{"success":true,"action":"Booking"}"#,
        ] {
            assert_eq!(verdict(reply, &[]), Err(Failure::Rejected), "{reply}");
        }
        // A hostname was expected and none came.
        let nameless = verdict(r#"{"success":true}"#, &["book.example"]);
        assert_eq!(nameless, Err(Failure::Rejected));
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
        assert_eq!(mixed, Failure::Transient("internal-error"));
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
        for failure in [Failure::Transient("x"), Failure::Misconfigured("x".into())] {
            let error = VerificationError::from(failure);
            assert_eq!(error, VerificationError::Unavailable);
        }
    }
}
