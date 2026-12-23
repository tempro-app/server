//! What is logged when a mail server refuses an email: the number of its
//! answer, never the text, which may quote the address.
//! A process of its own: `tracing` remembers per process who is interested in
//! an event, so tests running beside this one could silence it.

#![allow(clippy::expect_used, clippy::panic)]

#[path = "support/smtp_server.rs"]
mod smtp_server;

use std::fmt::Write as _;
use std::io;
use std::num::NonZeroU16;
use std::sync::{Arc, Mutex};

use smtp_server::{CLOSE, SmtpServer};
use tempro_core::{EmailAddress, EmailMessage, EmailSender as _, JobId};
use tempro_notify::{Credentials, SmtpSender, SmtpSettings, SmtpTls};
use uuid::Uuid;

#[derive(Clone, Default)]
struct Logs(Arc<Mutex<Vec<u8>>>);

impl io::Write for Logs {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().expect("logs").extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn an_answer_that_quotes_the_address_is_not_logged() {
    let logs = Logs::default();
    let writer = logs.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let mut shown = String::new();
    for replies in [
        &[][..],
        &[("AUTH", "535 no: user, correct horse")],
        &[("RCPT", "550 no ana@mail.example here")],
        &[("DATA", CLOSE)],
    ] {
        let server = SmtpServer::start(replies).await;
        let sender = SmtpSender::new(SmtpSettings {
            host: "127.0.0.1".to_owned(),
            port: NonZeroU16::new(server.address.port()).expect("port"),
            tls: SmtpTls::None,
            credentials: Some(Credentials {
                username: "user".to_owned(),
                password: "correct horse".to_owned(),
            }),
            from: "bookings@tempro.example".to_owned(),
        })
        .expect("sender");
        let message = EmailMessage {
            job: JobId::new(Uuid::from_u128(9)),
            to: EmailAddress::new("ana@mail.example").expect("email"),
            sender_name: "Luna".to_owned(),
            subject: "Subject".to_owned(),
            text: "booking#token".to_owned(),
            html: "booking#token".to_owned(),
            calendar: None,
        };
        let sent = sender.send(&message).await;
        write!(shown, "{sent:?}").expect("write");
    }
    let logged = logs.0.lock().expect("logs").clone();
    let logged = String::from_utf8(logged).expect("text");
    assert!(logged.contains("535") && logged.contains("550"), "{logged}");
    for private in ["ana", "horse", "user", "Luna", "Subject", "token"] {
        assert!(!logged.contains(private), "{private}: {logged}");
        assert!(!shown.contains(private), "{private}: {shown}");
    }
}
