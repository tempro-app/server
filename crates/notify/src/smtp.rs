//! Sends emails to a mail server over SMTP.

#[cfg(test)]
mod tests;

use std::error::Error as _;
use std::fmt;
use std::io;
use std::net::IpAddr;
use std::num::NonZeroU16;
use std::time::Duration;

use lettre::message::header::{ContentType, Header, HeaderName, HeaderValue};
use lettre::message::{Attachment, Mailbox, MultiPart, SinglePart};
use lettre::transport::smtp::Error as SmtpError;
use lettre::transport::smtp::authentication::{
    Credentials as LettreCredentials, DEFAULT_MECHANISMS,
};
use lettre::transport::smtp::client::{AsyncSmtpConnection, Tls, TlsParameters};
use lettre::transport::smtp::commands::{Data, Mail, Rcpt};
use lettre::transport::smtp::extension::{ClientId, Extension, MailBodyParameter, MailParameter};
use lettre::transport::smtp::response::{Response, Severity};
use lettre::{Address, Message};
use tempro_core::{DeliveryError, DeliveryFuture, EmailMessage, EmailSender, JobErrorCode};

/// How long a mail server may take.
#[derive(Debug, Clone, Copy)]
struct Timeouts {
    /// For the connection.
    connect: Duration,
    /// For everything: the client does not limit how long an answer takes. A
    /// handler has a minute, and it prepares the email too.
    total: Duration,
    /// To say goodbye afterwards. The result is known by then.
    close: Duration,
}

const TIMEOUTS: Timeouts = Timeouts {
    connect: Duration::from_secs(10),
    total: Duration::from_secs(30),
    close: Duration::from_secs(2),
};

/// The mail server did not answer in time. It may have taken the email.
pub(crate) const TIMEOUT: JobErrorCode = JobErrorCode::new("smtp_timeout");
/// The mail server could not be reached, or the connection was lost.
pub(crate) const CONNECTION: JobErrorCode = JobErrorCode::new("smtp_connection");
/// The connection could not be encrypted, or the certificate is not valid.
pub(crate) const TLS: JobErrorCode = JobErrorCode::new("smtp_tls");
/// The mail server does not accept the credentials, or wants some.
pub(crate) const AUTHENTICATION: JobErrorCode = JobErrorCode::new("smtp_authentication");
/// The mail server asks to try again later (4xx).
pub(crate) const DEFERRED: JobErrorCode = JobErrorCode::new("smtp_deferred");
/// The mail server refused the email for good (5xx).
pub(crate) const REFUSED: JobErrorCode = JobErrorCode::new("smtp_refused");
/// The mail server lacks something the settings need, such as STARTTLS.
pub(crate) const UNSUPPORTED: JobErrorCode = JobErrorCode::new("smtp_unsupported");
/// The address of the customer cannot be written to.
pub(crate) const ADDRESS: JobErrorCode = JobErrorCode::new("email_address");
/// The email could not be written.
pub(crate) const CONTENT: JobErrorCode = JobErrorCode::new("email_content");

/// How the connection is encrypted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmtpTls {
    /// It starts in clear and must be upgraded before anything is sent
    /// (usually port 587).
    StartTls,
    /// From the first byte (usually port 465).
    Implicit,
    /// It is not. For a mail server in the same machine or network.
    None,
}

/// How to log in to the mail server. `Debug` never shows the password.
#[derive(Clone)]
pub struct Credentials {
    /// The user name.
    pub username: String,
    /// The password.
    pub password: String,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials").finish_non_exhaustive()
    }
}

/// Which mail server to use, and as whom.
#[derive(Debug, Clone)]
pub struct SmtpSettings {
    /// Its host name or IP address.
    pub host: String,
    /// Its port.
    pub port: NonZeroU16,
    /// How the connection is encrypted.
    pub tls: SmtpTls,
    /// How to log in, if it asks for it.
    pub credentials: Option<Credentials>,
    /// The address emails are sent from, without a name.
    pub from: String,
}

/// Settings that cannot work. No message repeats a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SetupError {
    /// The host is neither a name nor an address.
    #[error("the mail server must be a host name or an IP address")]
    InvalidHost,
    /// The sender is not an address.
    #[error("the sender must be an email address such as bookings@example.com")]
    InvalidFrom,
    /// Anybody on the way could read the password.
    #[error("a password is only sent without encryption to this machine (localhost)")]
    CredentialsInClear,
    /// TLS needs the root certificates of the system.
    #[error("the root certificates of the system cannot be loaded")]
    RootCertificates,
}

/// Sends emails to a mail server, one connection each.
pub struct SmtpSender {
    host: String,
    port: u16,
    tls: Tls,
    credentials: Option<LettreCredentials>,
    from: Address,
    timeouts: Timeouts,
}

impl SmtpSender {
    /// Prepares the client. Nothing is sent, and the server is not reached.
    ///
    /// # Errors
    /// [`SetupError`].
    pub fn new(settings: SmtpSettings) -> Result<Self, SetupError> {
        Self::with(settings, TIMEOUTS)
    }

    fn with(settings: SmtpSettings, timeouts: Timeouts) -> Result<Self, SetupError> {
        let SmtpSettings {
            host,
            port,
            tls,
            credentials,
            from,
        } = settings;
        if !is_host(&host) {
            return Err(SetupError::InvalidHost);
        }
        if !from.is_ascii() {
            return Err(SetupError::InvalidFrom);
        }
        let from: Address = from.parse().map_err(|_| SetupError::InvalidFrom)?;
        if tls == SmtpTls::None && credentials.is_some() && !is_loopback(&host) {
            return Err(SetupError::CredentialsInClear);
        }
        let tls = match tls {
            SmtpTls::StartTls => Tls::Required(tls_parameters(&host)?),
            SmtpTls::Implicit => Tls::Wrapper(tls_parameters(&host)?),
            SmtpTls::None => Tls::None,
        };
        let credentials = credentials
            .map(|Credentials { username, password }| LettreCredentials::new(username, password));
        Ok(Self {
            host,
            port: port.get(),
            tls,
            credentials,
            from,
            timeouts,
        })
    }

    fn message(&self, email: &EmailMessage, to: Address) -> Result<Message, DeliveryError> {
        let invalid = |code| DeliveryError::Permanent(code);
        let id = format!("<{}@{}>", email.job.as_uuid(), self.from.domain());
        let message = Message::builder()
            .message_id(Some(id))
            .from(Mailbox::new(
                Some(email.sender_name.clone()),
                self.from.clone(),
            ))
            .to(Mailbox::new(None, to))
            .subject(&*email.subject)
            .header(AutoSubmitted);
        let body = MultiPart::alternative_plain_html(email.text.clone(), email.html.clone());
        let message = match &email.calendar {
            None => message.multipart(body),
            Some(calendar) => {
                let kind = ContentType::parse("text/calendar; charset=utf-8");
                let kind = kind.map_err(|_| invalid(CONTENT))?;
                let file: SinglePart =
                    Attachment::new("appointment.ics".to_owned()).body(calendar.clone(), kind);
                message.multipart(MultiPart::mixed().multipart(body).singlepart(file))
            }
        };
        message.map_err(|_| invalid(CONTENT))
    }

    /// Connects, encrypted if it must be. Nothing private is sent.
    async fn connect(&self) -> Result<AsyncSmtpConnection, SmtpError> {
        // By default it would be the name of this machine.
        let hello = ClientId::Domain(self.from.domain().to_owned());
        let implicit = match &self.tls {
            Tls::Wrapper(parameters) => Some(parameters.clone()),
            _ => None,
        };
        let address = (self.host.as_str(), self.port);
        let limit = Some(self.timeouts.connect);
        let mut connection =
            AsyncSmtpConnection::connect_tokio1(address, limit, &hello, implicit, None).await?;
        if let Tls::Required(parameters) = &self.tls {
            connection.starttls(parameters.clone(), &hello).await?;
        }
        Ok(connection)
    }

    /// Hands the email over. The connection stays open, whatever the result:
    /// the client of the library says goodbye before it tells, and waits for
    /// an answer that may not come.
    async fn hand_over(
        &self,
        connection: &mut AsyncSmtpConnection,
        to: Address,
        message: &[u8],
    ) -> Result<(), Failure> {
        if let Some(credentials) = &self.credentials {
            connection.auth(DEFAULT_MECHANISMS, credentials).await?;
        }
        let mut options = Vec::new();
        for (needed, extension, option) in [
            (
                !AsRef::<str>::as_ref(&to).is_ascii(),
                Extension::SmtpUtfEight,
                MailParameter::SmtpUtfEight,
            ),
            (
                !message.is_ascii(),
                Extension::EightBitMime,
                MailParameter::Body(MailBodyParameter::EightBitMime),
            ),
        ] {
            if needed {
                if !connection.server_info().supports_feature(extension) {
                    return Err(Failure::Unsupported);
                }
                options.push(option);
            }
        }
        let from = Some(self.from.clone());
        connection.command(Mail::new(from, options)).await?;
        connection.command(Rcpt::new(to, Vec::new())).await?;
        let ready = connection.command(Data).await?;
        expect(&ready, Severity::PositiveIntermediate)?;
        let taken = connection.message(message).await?;
        expect(&taken, Severity::PositiveCompletion)
    }

    async fn deliver(&self, email: &EmailMessage) -> Result<(), DeliveryError> {
        let to = email.to.as_str().parse::<Address>();
        let to = to.map_err(|_| DeliveryError::Permanent(ADDRESS))?;
        let message = self.message(email, to.clone())?.formatted();
        let sending = async {
            let mut connection = self.connect().await?;
            let result = self.hand_over(&mut connection, to, &message).await;
            Ok::<_, Failure>((connection, result))
        };
        let sent = tokio::time::timeout(self.timeouts.total, sending).await;
        let result = match sent {
            Err(_) => return Err(DeliveryError::Temporary(TIMEOUT)),
            Ok(Err(failure)) => Err(failure),
            Ok(Ok((mut connection, result))) => {
                // Only a courtesy: the result stands.
                let closing = connection.abort();
                let _ = tokio::time::timeout(self.timeouts.close, closing).await;
                result
            }
        };
        result.map_err(|failure| match failure {
            Failure::Unsupported => DeliveryError::Temporary(UNSUPPORTED),
            Failure::OutOfPlace => DeliveryError::Temporary(CONNECTION),
            Failure::Smtp(error) => {
                // Only the number: the text of an answer may quote the address.
                if let Some(status) = error.status() {
                    tracing::warn!(%status, "the mail server did not take an email");
                }
                classified(&error)
            }
        })
    }
}

/// Why an email was not handed over.
enum Failure {
    /// The server lacks an extension that this email needs.
    Unsupported,
    /// A positive answer, but to something else.
    OutOfPlace,
    Smtp(SmtpError),
}

impl From<SmtpError> for Failure {
    fn from(error: SmtpError) -> Self {
        Self::Smtp(error)
    }
}

fn expect(response: &Response, severity: Severity) -> Result<(), Failure> {
    if response.code().severity == severity {
        Ok(())
    } else {
        Err(Failure::OutOfPlace)
    }
}

fn classified(error: &SmtpError) -> DeliveryError {
    use DeliveryError::{Permanent, Temporary};
    if error.is_timeout() {
        return Temporary(TIMEOUT);
    }
    let status = error.status().map(|status| status.to_string());
    // Wrong credentials are a mistake of whoever runs the server, who can
    // correct it while the emails wait.
    if status.is_some_and(|status| ["530", "534", "535", "538"].contains(&&*status)) {
        return Temporary(AUTHENTICATION);
    }
    if error.is_permanent() {
        Permanent(REFUSED)
    } else if error.is_transient() {
        Temporary(DEFERRED)
    } else if error.is_tls() || is_handshake(error) {
        Temporary(TLS)
    } else if error.is_client() {
        Temporary(UNSUPPORTED)
    } else {
        Temporary(CONNECTION)
    }
}

/// Whether TLS itself failed, for example because of the certificate. That
/// comes as a failure to read or write.
fn is_handshake(error: &SmtpError) -> bool {
    let mut source = error.source();
    while let Some(error) = source {
        let inner = error
            .downcast_ref::<io::Error>()
            .and_then(io::Error::get_ref)
            .and_then(|inner| inner.downcast_ref::<rustls::Error>());
        if inner.is_some() {
            return true;
        }
        source = error.source();
    }
    false
}

fn tls_parameters(host: &str) -> Result<TlsParameters, SetupError> {
    // The client ignores what it cannot load and would trust nobody.
    if rustls_native_certs::load_native_certs().certs.is_empty() {
        return Err(SetupError::RootCertificates);
    }
    TlsParameters::new(host.to_owned()).map_err(|_| SetupError::RootCertificates)
}

fn is_host(host: &str) -> bool {
    let is_label = |label: &str| {
        (1..=63).contains(&label.len())
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    };
    host.parse::<IpAddr>().is_ok() || (host.len() <= 253 && host.split('.').all(is_label))
}

fn is_loopback(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse()
            .is_ok_and(|address: IpAddr| address.is_loopback())
}

/// Tells programs that answer on their own, such as holiday notices, not to
/// (RFC 3834).
#[derive(Clone)]
struct AutoSubmitted;

impl Header for AutoSubmitted {
    fn name() -> HeaderName {
        HeaderName::new_from_ascii_str("Auto-Submitted")
    }

    fn parse(_: &str) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        Ok(Self)
    }

    fn display(&self) -> HeaderValue {
        HeaderValue::new(Self::name(), "auto-generated".to_owned())
    }
}

impl fmt::Debug for SmtpSender {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SmtpSender").finish_non_exhaustive()
    }
}

impl EmailSender for SmtpSender {
    fn send<'a>(&'a self, message: &'a EmailMessage) -> DeliveryFuture<'a> {
        Box::pin(self.deliver(message))
    }
}
