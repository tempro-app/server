//! Settings of the mail server that sends the emails to customers.

use serde::{Deserialize, Serialize};

use super::protection::SecretKey;

/// The mail server. Without it no email is sent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SmtpConfig {
    #[serde(default)]
    host: String,
    /// By default the usual one for the kind of encryption.
    #[serde(default)]
    pub(crate) port: Option<u16>,
    #[serde(default)]
    tls: String,
    #[serde(default)]
    username: String,
    #[serde(default)]
    password: SecretKey,
    #[serde(default)]
    from: String,
}

/// The variables that hold text and are never read as anything else: a
/// password of digits would become a number and lose its zeros.
pub(super) const TEXTS: [&str; 5] = [
    "smtp__host",
    "smtp__tls",
    "smtp__username",
    "smtp__password",
    "smtp__from",
];

fn set(text: &str) -> Option<&str> {
    Some(text.trim()).filter(|text| !text.is_empty())
}

impl SmtpConfig {
    /// Host name or address.
    pub(crate) fn host(&self) -> Option<&str> {
        set(&self.host)
    }

    /// `starttls`, `implicit` or `none`.
    pub(crate) fn tls(&self) -> Option<&str> {
        set(&self.tls)
    }

    pub(crate) fn username(&self) -> Option<&str> {
        set(&self.username)
    }

    /// The password as it was given, or `None` when it is blank. Never log it.
    pub(crate) fn password(&self) -> Option<&str> {
        let password = self.password.expose();
        set(password).map(|_| password)
    }

    /// The address of the sender.
    pub(crate) fn from(&self) -> Option<&str> {
        set(&self.from)
    }
}

#[cfg(test)]
// `figment::Jail` closures must return `figment::Error`, which is large by design.
#[allow(clippy::result_large_err)]
mod tests {
    use std::path::Path;

    use figment::Jail;

    use super::*;
    use crate::config::Config;

    const PREFIX: &str = "TEMPRO_SMTP_TEST_";

    fn load(vars: &[(&str, &str)], file: &str) -> Result<SmtpConfig, String> {
        let mut loaded = None;
        Jail::expect_with(|jail| {
            jail.create_file("tempro.toml", file)?;
            for (key, value) in vars {
                jail.set_env(format!("{PREFIX}SMTP__{key}"), value);
            }
            let path = Path::new("tempro.toml");
            loaded = Some(Config::load_with_env_prefix(Some(path), PREFIX));
            Ok(())
        });
        let loaded = loaded.expect("loaded");
        loaded
            .map(|config| config.smtp)
            .map_err(|e| format!("{e} {e:?}"))
    }

    #[test]
    fn by_default_there_is_no_mail_server() {
        assert_eq!(load(&[], "").expect("valid"), SmtpConfig::default());
        for blank in ["", "  "] {
            let vars = ["HOST", "PORT", "TLS", "USERNAME", "PASSWORD", "FROM"];
            let vars = vars.map(|name| (name, blank));
            let smtp = load(&vars, "").expect("valid");
            assert_eq!(smtp, SmtpConfig::default());
            assert_eq!((smtp.host(), smtp.password()), (None, None));
        }
    }

    #[test]
    fn everything_comes_from_the_environment_or_the_file() {
        let vars = [
            ("HOST", " smtp.example.com "),
            ("PORT", "2525"),
            ("TLS", "implicit"),
            ("USERNAME", "tempro"),
            ("PASSWORD", "from the environment"),
            ("FROM", "bookings@example.com"),
        ];
        let file = "[smtp]\nhost = 'file.example.com'\nport = 465\npassword = 'from the file'";
        let smtp = load(&vars, file).expect("valid");
        assert_eq!(smtp.host(), Some("smtp.example.com"));
        assert_eq!((smtp.port, smtp.tls()), (Some(2525), Some("implicit")));
        assert_eq!(smtp.username(), Some("tempro"));
        assert_eq!(smtp.password(), Some("from the environment"));
        assert_eq!(smtp.from(), Some("bookings@example.com"));

        let smtp = load(&[("HOST", ""), ("PASSWORD", " ")], file).expect("valid");
        assert_eq!(smtp.host(), Some("file.example.com"));
        assert_eq!((smtp.port, smtp.tls()), (Some(465), None));
        assert_eq!(smtp.password(), Some("from the file"));
        assert_eq!((smtp.username(), smtp.from()), (None, None));
    }

    #[test]
    fn a_password_is_taken_as_it_is() {
        for password in [
            "0012",
            "1e5",
            "true",
            "[a, b]",
            "{a=1}",
            "\"quoted\"",
            "'x'",
            " spaces ",
            "a=b,c",
            "ñ#",
        ] {
            let vars = [("PASSWORD", password), ("USERNAME", "007")];
            let smtp = load(&vars, "").expect(password);
            assert_eq!(smtp.password(), Some(password));
            assert_eq!(smtp.username(), Some("007"));
        }
    }

    #[test]
    fn the_password_is_never_shown() {
        let smtp = load(&[("PASSWORD", "S3CRET")], "").expect("valid");
        let json = serde_json::to_string(&smtp).expect("JSON");
        for shown in [format!("{smtp:?}"), json] {
            assert!(!shown.contains("S3CRET"), "{shown}");
            assert!(shown.contains("[redacted]"), "{shown}");
        }
        // Without quotes it is not a text, and the error must not repeat it.
        for value in ["12345678", "-12345678", "1234.5678", "[12345678]", "true"] {
            let error = load(&[], &format!("smtp.password = {value}")).expect_err(value);
            assert!(!error.contains("5678"), "{error}");
            assert!(error.contains("password"), "{error}");
        }
    }
}
