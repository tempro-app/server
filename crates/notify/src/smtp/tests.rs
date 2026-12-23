use std::time::Instant;

use tempro_core::{EmailAddress, JobId};
use uuid::Uuid;

use super::*;
use crate::testing::HOSTILE;

#[path = "../../tests/support/smtp_server.rs"]
mod smtp_server;

use smtp_server::{CLOSE, Replies, SILENCE, SmtpServer};

const PASSWORD: &str = "correct horse";

fn settings(server: &SmtpServer) -> SmtpSettings {
    SmtpSettings {
        host: server.address.ip().to_string(),
        port: NonZeroU16::new(server.address.port()).expect("port"),
        tls: SmtpTls::None,
        credentials: Some(Credentials {
            username: "tempro".to_owned(),
            password: PASSWORD.to_owned(),
        }),
        from: "bookings@tempro.example".to_owned(),
    }
}

fn message() -> EmailMessage {
    EmailMessage {
        job: JobId::new(Uuid::from_u128(9)),
        to: EmailAddress::new("ana@mail.example").expect("email"),
        sender_name: "Peluquería Luna".to_owned(),
        subject: "Cita confirmada en Peluquería Luna".to_owned(),
        text: "Día: lunes\n.\nun punto solo\n".to_owned(),
        html: "<p>Día: lunes</p>".to_owned(),
        calendar: Some(format!("BEGIN:VCALENDAR\r\nX:{}\r\n ñ\r\n", "a".repeat(73))),
    }
}

fn short() -> Timeouts {
    Timeouts {
        connect: Duration::from_secs(1),
        total: Duration::from_secs(2),
        close: Duration::from_millis(200),
    }
}

async fn send_to(replies: Replies) -> (Result<(), DeliveryError>, SmtpServer) {
    let server = SmtpServer::start(replies).await;
    let sender = SmtpSender::with(settings(&server), short()).expect("sender");
    (sender.send(&message()).await, server)
}

#[tokio::test]
async fn an_email_arrives_as_it_was_written() {
    let (sent, server) = send_to(&[]).await;
    assert_eq!(sent, Ok(()));
    let [received] = &server.messages()[..] else {
        panic!("one message");
    };
    assert_eq!(received.from, "bookings@tempro.example");
    assert_eq!(received.to, "ana@mail.example");
    let from = received.header("From");
    assert_eq!(from, "Peluquería Luna <bookings@tempro.example>");
    assert_eq!(received.header("To"), "ana@mail.example");
    assert_eq!(received.header("Subject"), message().subject);
    assert_eq!(received.header("Auto-Submitted"), "auto-generated");
    assert!(!received.header("Date").is_empty());
    assert_eq!(
        received.header("Message-ID"),
        "<00000000-0000-0000-0000-000000000009@tempro.example>"
    );
    let text = received.part("text/plain");
    assert_eq!(text.replace("\r\n", "\n"), message().text);
    assert_eq!(received.part("text/html"), message().html);
    assert_eq!(Some(received.part("text/calendar")), message().calendar);
    assert!(received.raw.contains("filename=\"appointment.ics\""));
    // The name of the machine is nobody's business.
    assert_eq!(server.commands()[0], "EHLO tempro.example");
}

#[tokio::test]
async fn without_a_calendar_there_is_no_attachment() {
    let server = SmtpServer::start(&[]).await;
    let mut settings = settings(&server);
    settings.credentials = None;
    let sender = SmtpSender::new(settings).expect("sender");
    let mut message = message();
    message.calendar = None;
    assert_eq!(sender.send(&message).await, Ok(()));
    let received = &server.messages()[0];
    assert!(!received.has_part("text/calendar"));
    assert!(!received.raw.contains("Content-Disposition: attachment"));
    assert!(received.has_part("multipart/alternative"));
    let commands = server.commands();
    assert!(!commands.iter().any(|line| line.starts_with("AUTH")));
}

/// Names cannot reach this with a line break, but nothing here relies on it.
#[tokio::test]
async fn names_cannot_add_headers_or_recipients() {
    let server = SmtpServer::start(&[]).await;
    let sender = SmtpSender::new(settings(&server)).expect("sender");
    let break_out = "Luna\r\nBcc: spy@evil.example\r\n\r\nbody";
    let quotes = "Luna\" <spy@evil.example>, \"x";
    for name in [break_out, "Luna\nBcc: spy@evil.example", quotes, HOSTILE] {
        let mut message = message();
        name.clone_into(&mut message.sender_name);
        message.subject = format!("Cita en {name}");
        // Refusing to write it would be fine too.
        let _ = sender.send(&message).await;
    }
    let messages = server.messages();
    assert!(messages.len() >= 2, "names without line breaks are fine");
    for received in messages {
        assert_eq!(received.to, "ana@mail.example");
        let headers = received.headers();
        let allowed = [
            "Message-ID",
            "From",
            "To",
            "Subject",
            "Auto-Submitted",
            "MIME-Version",
            "Date",
            "Content-Type",
        ];
        for header in &headers {
            let name = header.split(':').next().unwrap_or_default();
            assert!(allowed.contains(&name), "{header}");
        }
        let from = received.header("From");
        assert!(from.ends_with(" <bookings@tempro.example>"), "{from}");
        let recipients = server.commands();
        let mut recipients = recipients.iter().filter(|c| c.starts_with("RCPT"));
        assert!(recipients.all(|line| line.contains("<ana@mail.example>")));
    }
}

#[tokio::test]
async fn failures_are_told_apart() {
    use DeliveryError::{Permanent, Temporary};
    let cases: [(Replies, DeliveryError); 16] = [
        (&[("CONNECT", CLOSE)], Temporary(CONNECTION)),
        (&[("CONNECT", "gibberish")], Temporary(CONNECTION)),
        (&[("CONNECT", "421 closing")], Temporary(DEFERRED)),
        (&[("CONNECT", SILENCE)], Temporary(TIMEOUT)),
        (&[("EHLO", "250 test")], Temporary(UNSUPPORTED)),
        (&[("AUTH", "454 later")], Temporary(DEFERRED)),
        (&[("AUTH", "534 weak")], Temporary(AUTHENTICATION)),
        (&[("AUTH", "535 no")], Temporary(AUTHENTICATION)),
        (&[("AUTH", "538 encrypt")], Temporary(AUTHENTICATION)),
        (&[("MAIL", "530 who")], Temporary(AUTHENTICATION)),
        (&[("MAIL", "550 no")], Permanent(REFUSED)),
        (&[("RCPT", "450 busy")], Temporary(DEFERRED)),
        (&[("RCPT", "550 ana@mail.example")], Permanent(REFUSED)),
        (&[("DATA", CLOSE)], Temporary(CONNECTION)),
        (&[(".", "552 too big")], Permanent(REFUSED)),
        (&[(".", SILENCE)], Temporary(TIMEOUT)),
    ];
    for (replies, expected) in cases {
        let (sent, server) = send_to(replies).await;
        assert_eq!(sent, Err(expected), "{replies:?}");
        assert!(server.messages().is_empty(), "{replies:?}");
    }
    // Nobody listens there any more.
    let mut nowhere = settings(&SmtpServer::start(&[]).await);
    let free = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = free.local_addr().expect("address").port();
    drop(free);
    nowhere.port = NonZeroU16::new(port).expect("port");
    let sender = SmtpSender::with(nowhere, short()).expect("sender");
    let unreachable = sender.send(&message()).await.expect_err("nobody");
    assert!(
        [Temporary(CONNECTION), Temporary(TIMEOUT)].contains(&unreachable),
        "Windows keeps trying a closed port for a while: {unreachable:?}"
    );
}

/// What the server said about the email is final. An accepted one that counted
/// as a failure would be sent again.
#[tokio::test]
async fn the_goodbye_does_not_change_the_result() {
    use DeliveryError::{Permanent, Temporary};
    let cases: [(Replies, Result<(), DeliveryError>); 9] = [
        (&[("QUIT", SILENCE)], Ok(())),
        (&[("QUIT", CLOSE)], Ok(())),
        (&[("QUIT", "554 no")], Ok(())),
        (
            &[(".", "552 no"), ("QUIT", SILENCE)],
            Err(Permanent(REFUSED)),
        ),
        (
            &[("DATA", "554 no"), ("QUIT", SILENCE)],
            Err(Permanent(REFUSED)),
        ),
        (
            &[("RCPT", "550 no"), ("QUIT", SILENCE)],
            Err(Permanent(REFUSED)),
        ),
        (
            &[("MAIL", "550 no"), ("QUIT", SILENCE)],
            Err(Permanent(REFUSED)),
        ),
        (
            &[(".", "451 no"), ("QUIT", SILENCE)],
            Err(Temporary(DEFERRED)),
        ),
        (
            &[("AUTH", "535 no"), ("QUIT", SILENCE)],
            Err(Temporary(AUTHENTICATION)),
        ),
    ];
    for (replies, expected) in cases {
        let (sent, server) = send_to(replies).await;
        assert_eq!(sent, expected, "{replies:?}");
        assert_eq!(server.messages().len(), usize::from(expected.is_ok()));
        assert_eq!(server.commands().last().map(String::as_str), Some("QUIT"));
    }
}

/// A positive answer to another question is not a yes.
#[tokio::test]
async fn an_answer_out_of_place_is_not_an_acceptance() {
    let cases: [Replies; 2] = [&[("DATA", "250 fine")], &[(".", "354 go on")]];
    for replies in cases {
        let (sent, server) = send_to(replies).await;
        assert_eq!(
            sent,
            Err(DeliveryError::Temporary(CONNECTION)),
            "{replies:?}"
        );
        assert!(server.messages().is_empty());
    }
}

/// Whoever runs the mail server can correct what is missing.
#[tokio::test]
async fn what_the_server_lacks_is_not_the_fault_of_the_address() {
    let without_login: Replies = &[("EHLO", "250-test\r\n250 SMTPUTF8")];
    for (replies, tls) in [
        (&[][..], SmtpTls::None),
        (without_login, SmtpTls::None),
        (&[], SmtpTls::StartTls),
    ] {
        let server = SmtpServer::start(replies).await;
        let settings = SmtpSettings {
            tls,
            ..settings(&server)
        };
        let sender = SmtpSender::with(settings, short()).expect("sender");
        let mut message = message();
        message.to = EmailAddress::new("peluquería@mail.example").expect("email");
        let sent = sender.send(&message).await;
        assert_eq!(
            sent,
            Err(DeliveryError::Temporary(UNSUPPORTED)),
            "{replies:?}"
        );
        assert!(server.messages().is_empty());
    }
    let able: Replies = &[(
        "EHLO",
        "250-test\r\n250-SMTPUTF8\r\n250-8BITMIME\r\n250 AUTH PLAIN",
    )];
    let server = SmtpServer::start(able).await;
    let sender = SmtpSender::with(settings(&server), short()).expect("sender");
    let mut message = message();
    message.to = EmailAddress::new("peluquería@mail.example").expect("email");
    assert_eq!(sender.send(&message).await, Ok(()));
    assert_eq!(server.messages()[0].to, "peluquería@mail.example");
}

#[tokio::test]
async fn a_slow_server_is_given_up_in_time_whatever_it_does() {
    let server = SmtpServer::start(&[(".", SILENCE)]).await;
    let timeouts = Timeouts {
        connect: Duration::from_mins(5),
        total: Duration::from_millis(500),
        close: Duration::from_millis(200),
    };
    let sender = SmtpSender::with(settings(&server), timeouts).expect("sender");
    let started = Instant::now();
    let sent = sender.send(&message()).await;
    assert_eq!(sent, Err(DeliveryError::Temporary(TIMEOUT)));
    assert!(started.elapsed() < Duration::from_secs(10));
    // Well below the minute a handler has.
    assert!(TIMEOUTS.total + TIMEOUTS.close <= Duration::from_secs(35));
    assert!(TIMEOUTS.connect < TIMEOUTS.total);
}

#[tokio::test]
async fn nothing_is_sent_before_the_connection_is_encrypted() {
    for (tls, code) in [(SmtpTls::StartTls, UNSUPPORTED), (SmtpTls::Implicit, TLS)] {
        let server = SmtpServer::start(&[]).await;
        let settings = SmtpSettings {
            tls,
            ..settings(&server)
        };
        let sender = SmtpSender::with(settings, short()).expect("sender");
        let sent = sender.send(&message()).await;
        assert_eq!(sent, Err(DeliveryError::Temporary(code)), "{tls:?}");
        for command in server.commands() {
            for secret in ["AUTH", "MAIL", "RCPT", "ana"] {
                assert!(!command.contains(secret), "{tls:?}: {command}");
            }
        }
    }
}

#[tokio::test]
async fn addresses_that_cannot_be_written_to_are_given_up() {
    let server = SmtpServer::start(&[]).await;
    let sender = SmtpSender::new(settings(&server)).expect("sender");
    for address in ["a,b@mail.example", "a<b@mail.example", "ana@-mail.example"] {
        let mut message = message();
        message.to = EmailAddress::new(address).expect("basic shape");
        let sent = sender.send(&message).await;
        assert_eq!(sent, Err(DeliveryError::Permanent(ADDRESS)), "{address}");
    }
    assert!(server.messages().is_empty());
}

#[test]
fn settings_that_cannot_work_are_refused() {
    let good = SmtpSettings {
        host: "smtp.example.com".to_owned(),
        port: NonZeroU16::new(587).expect("port"),
        tls: SmtpTls::StartTls,
        credentials: None,
        from: "bookings@example.com".to_owned(),
    };
    let check = |settings: SmtpSettings| SmtpSender::new(settings).err();
    assert_eq!(check(good.clone()), None);
    for host in [
        "",
        " ",
        "smtp.example.com:587",
        "smtp://x",
        "a b",
        "-a",
        "a..b",
        "ñ.example",
    ] {
        let host = host.to_owned();
        let settings = SmtpSettings {
            host,
            ..good.clone()
        };
        assert_eq!(check(settings), Some(SetupError::InvalidHost));
    }
    for from in [
        "",
        "bookings",
        "Luna <bookings@example.com>",
        "a@b\r\nx: y",
        "ñ@example.com",
    ] {
        let from = from.to_owned();
        let settings = SmtpSettings {
            from,
            ..good.clone()
        };
        assert_eq!(check(settings), Some(SetupError::InvalidFrom));
    }
}

#[test]
fn a_password_is_only_sent_in_clear_to_this_machine() {
    let with = |host: &str, tls| {
        let settings = SmtpSettings {
            host: host.to_owned(),
            port: NonZeroU16::new(25).expect("port"),
            tls,
            credentials: Some(Credentials {
                username: "tempro".to_owned(),
                password: PASSWORD.to_owned(),
            }),
            from: "bookings@example.com".to_owned(),
        };
        SmtpSender::new(settings).err()
    };
    for host in ["localhost", "LOCALHOST", "127.0.0.1", "127.8.8.8", "::1"] {
        assert_eq!(with(host, SmtpTls::None), None, "{host}");
    }
    for host in ["10.0.0.5", "mail", "localhost.example.com", "::2"] {
        let refused = with(host, SmtpTls::None);
        assert_eq!(refused, Some(SetupError::CredentialsInClear), "{host}");
        for tls in [SmtpTls::StartTls, SmtpTls::Implicit] {
            assert_eq!(with(host, tls), None, "{host}");
        }
    }
}

#[test]
fn nothing_private_is_shown() {
    let settings = SmtpSettings {
        host: "smtp.example.com".to_owned(),
        port: NonZeroU16::new(587).expect("port"),
        tls: SmtpTls::StartTls,
        credentials: Some(Credentials {
            username: "tempro".to_owned(),
            password: PASSWORD.to_owned(),
        }),
        from: "bookings@example.com".to_owned(),
    };
    let shown = format!("{settings:?} {:?}", SmtpSender::new(settings.clone()));
    assert!(shown.contains("SmtpSender"), "{shown}");
    assert!(!shown.contains("correct"), "{shown}");
}
