//! Builds the mail client from the configuration.

use std::num::NonZeroU16;
use std::sync::Arc;

use anyhow::Context as _;
use tempro_api::PublicUrl;
use tempro_core::{BookingLinks, EmailSender};
use tempro_notify::{Credentials, SetupError, SmtpSender, SmtpSettings, SmtpTls};

use crate::config::{Config, SmtpConfig};

/// What it takes to write to customers and members.
#[derive(Clone)]
pub(crate) struct Mail {
    pub(crate) sender: Arc<dyn EmailSender>,
    pub(crate) links: Arc<dyn BookingLinks>,
}

/// Checks the settings, without reaching the mail server. `None` when there
/// are none: no email is sent.
///
/// # Errors
/// Returns an error for settings that are incomplete or cannot work, and
/// without a public address: the emails have links. It names the variable and
/// never repeats a secret.
pub(crate) fn build(
    config: &Config,
    public_url: Option<&PublicUrl>,
) -> anyhow::Result<Option<Mail>> {
    let Some(settings) = settings(&config.smtp)? else {
        tracing::info!(
            "no mail server (TEMPRO_SMTP__HOST): customers get no emails and nobody can sign in \
             to the panel"
        );
        return Ok(None);
    };
    let (host, port, tls) = (settings.host.clone(), settings.port, settings.tls);
    let sender = SmtpSender::new(settings).map_err(|error| {
        let name = match error {
            SetupError::InvalidHost => "TEMPRO_SMTP__HOST",
            SetupError::InvalidFrom => "TEMPRO_SMTP__FROM",
            SetupError::CredentialsInClear | SetupError::RootCertificates => "TEMPRO_SMTP__TLS",
        };
        anyhow::Error::new(error).context(name)
    })?;
    let links = public_url.context(
        "TEMPRO_SMTP__HOST is set but TEMPRO_PUBLIC_URL is not: the emails have links to the \
         booking pages",
    )?;
    tracing::info!(
        host,
        port,
        ?tls,
        "customers get the emails that each business chose, and members their codes to sign in"
    );
    Ok(Some(Mail {
        sender: Arc::new(sender),
        links: Arc::new(links.clone()),
    }))
}

/// Whether this configuration has a mail server, for the commands that leave
/// emails in the queue for the worker of the server.
///
/// # Errors
/// As [`build`], for incomplete settings.
pub(crate) fn is_set(config: &Config) -> anyhow::Result<bool> {
    settings(&config.smtp).map(|settings| settings.is_some())
}

/// `None` when nothing is set.
fn settings(smtp: &SmtpConfig) -> anyhow::Result<Option<SmtpSettings>> {
    let texts = [
        smtp.host(),
        smtp.tls(),
        smtp.username(),
        smtp.password(),
        smtp.from(),
    ];
    if smtp.port.is_none() && texts.iter().all(Option::is_none) {
        return Ok(None);
    }
    let missing = |name: &str| {
        format!("{name} is not set but other TEMPRO_SMTP__ settings are: set it, or none of them")
    };
    let host = smtp.host().with_context(|| missing("TEMPRO_SMTP__HOST"))?;
    let from = smtp.from().with_context(|| missing("TEMPRO_SMTP__FROM"))?;
    let (tls, port) = match smtp.tls().map(str::to_ascii_lowercase).as_deref() {
        None | Some("starttls") => (SmtpTls::StartTls, 587),
        Some("implicit") => (SmtpTls::Implicit, 465),
        Some("none") => (SmtpTls::None, 25),
        Some(_) => anyhow::bail!("TEMPRO_SMTP__TLS must be starttls, implicit or none"),
    };
    let port = NonZeroU16::new(smtp.port.unwrap_or(port));
    let port = port.context("TEMPRO_SMTP__PORT must be a number from 1 to 65535")?;
    let credentials = match (smtp.username(), smtp.password()) {
        (Some(username), Some(password)) => Some(Credentials {
            username: username.to_owned(),
            password: password.to_owned(),
        }),
        (None, None) => None,
        (Some(_), None) => anyhow::bail!(
            "TEMPRO_SMTP__USERNAME is set but TEMPRO_SMTP__PASSWORD is not: set both or neither"
        ),
        (None, Some(_)) => anyhow::bail!(
            "TEMPRO_SMTP__PASSWORD is set but TEMPRO_SMTP__USERNAME is not: set both or neither"
        ),
    };
    Ok(Some(SmtpSettings {
        host: host.to_owned(),
        port,
        tls,
        credentials,
        from: from.to_owned(),
    }))
}

#[cfg(test)]
mod tests {
    use figment::Figment;
    use figment::providers::{Format as _, Serialized, Toml};

    use super::*;

    const HOST: &str = "host = 'smtp.example.com'\n";
    const FROM: &str = "from = 'bookings@example.com'\n";
    const LOGIN: &str = "username = 'tempro'\npassword = 'S3CRET'\n";

    fn config(smtp: &str) -> Config {
        Figment::from(Serialized::defaults(Config::default()))
            .merge(Toml::string(&format!("[smtp]\n{smtp}")))
            .extract()
            .expect("configuration")
    }

    /// Whether emails are sent.
    fn built(smtp: &str) -> Result<bool, String> {
        let url = PublicUrl::parse("https://book.example").expect("address");
        build(&config(smtp), Some(&url))
            .map(|mail| mail.is_some())
            .map_err(|error| format!("{error:#}"))
    }

    #[test]
    fn emails_are_off_without_settings() {
        assert_eq!(built(""), Ok(false));
        assert_eq!(built("host = ' '\nfrom = ''\npassword = ''"), Ok(false));
        assert!(build(&config(""), None).expect("valid").is_none());
    }

    #[test]
    fn a_command_knows_whether_the_server_sends_emails() {
        let set = |smtp: &str| is_set(&config(smtp)).ok();
        assert_eq!(set(""), Some(false));
        assert_eq!(set(&format!("{HOST}{FROM}")), Some(true));
        assert_eq!(set(HOST), None);
    }

    #[test]
    fn a_host_and_a_sender_are_enough() {
        for more in [
            "",
            "tls = 'none'",
            "tls = 'STARTTLS'",
            "tls = 'implicit'\nport = 2465",
            LOGIN,
        ] {
            assert_eq!(built(&format!("{HOST}{FROM}{more}")), Ok(true), "{more}");
        }
    }

    #[test]
    fn the_port_and_the_encryption_have_defaults() {
        let read = |more: &str| {
            let config = config(&format!("{HOST}{FROM}{more}"));
            let settings = settings(&config.smtp).expect("valid").expect("set");
            (settings.tls, settings.port.get())
        };
        assert_eq!(read(""), (SmtpTls::StartTls, 587));
        assert_eq!(read("tls = 'starttls'"), (SmtpTls::StartTls, 587));
        assert_eq!(read("tls = 'implicit'"), (SmtpTls::Implicit, 465));
        assert_eq!(read("tls = 'none'"), (SmtpTls::None, 25));
        assert_eq!(read("tls = 'none'\nport = 1025"), (SmtpTls::None, 1025));
        let config = config(&format!("{HOST}{FROM}{LOGIN}"));
        let settings = settings(&config.smtp).expect("valid").expect("set");
        let login = settings.credentials.expect("credentials");
        assert_eq!((&*login.username, &*login.password), ("tempro", "S3CRET"));
        assert_eq!(settings.host, "smtp.example.com");
        assert_eq!(settings.from, "bookings@example.com");
    }

    #[test]
    fn incomplete_or_unusable_settings_stop_the_start_and_are_named() {
        for (smtp, name) in [
            (HOST.to_owned(), "FROM"),
            (FROM.to_owned(), "HOST"),
            (LOGIN.to_owned(), "HOST"),
            ("port = 587".to_owned(), "HOST"),
            ("tls = 'none'".to_owned(), "HOST"),
            (format!("{HOST}{FROM}username = 'tempro'"), "PASSWORD"),
            (format!("{HOST}{FROM}password = 'S3CRET'"), "USERNAME"),
            (format!("{HOST}{FROM}tls = 'S3CRET'"), "TLS"),
            (format!("{HOST}{FROM}port = 0"), "PORT"),
            (format!("host = 'smtp://a:S3CRET@b'\n{FROM}"), "HOST"),
            (format!("{HOST}from = 'S3CRET'"), "FROM"),
            (format!("{HOST}{FROM}{LOGIN}tls = 'none'"), "TLS"),
        ] {
            let error = built(&smtp).expect_err(&smtp);
            let name = format!("TEMPRO_SMTP__{name}");
            assert!(error.contains(&name), "{smtp}: {error}");
            assert!(!error.contains("S3CRET"), "{error}");
        }
        let local = format!("host = 'localhost'\n{FROM}{LOGIN}tls = 'none'");
        assert_eq!(built(&local), Ok(true), "nobody is on the way");
    }

    #[test]
    fn emails_need_the_public_address() {
        let config = config(&format!("{HOST}{FROM}"));
        let error = build(&config, None).err().expect("links").to_string();
        assert!(error.contains("TEMPRO_PUBLIC_URL"), "{error}");
    }
}
