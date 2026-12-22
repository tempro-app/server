//! The adapter against a local server that answers what it is told to.

use std::io::Write;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tempro_core::VerificationError::{self, Rejected, Unavailable};
use tempro_core::VerificationToken;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpSocket, TcpStream};

use super::*;

const SECRET: &str = "0x4SECRET-of-the-widget";
const TOKEN: &str = "TOKEN.of.the.customer";
const GOOD: &str = r#"{"success":true,"hostname":"book.example","action":"booking"}"#;

/// What the fake server does with one connection.
#[derive(Clone)]
enum Act {
    /// Answers with a status and a body.
    Answer(u16, String),
    /// Redirects to itself.
    Redirect,
    /// Closes without an answer.
    HangUp,
    /// Never answers.
    Stall,
}

fn answer(body: &str) -> Act {
    Act::Answer(200, body.to_owned())
}

fn refusal(code: &str) -> Act {
    answer(&json!({ "success": false, "error-codes": [code] }).to_string())
}

struct Fake {
    endpoint: Uri,
    received: Arc<Mutex<Vec<Value>>>,
}

impl Fake {
    /// Plays `acts` in order, one per connection, and repeats the last one.
    async fn start(acts: Vec<Act>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let address = listener.local_addr().expect("address");
        let received = Arc::new(Mutex::new(Vec::new()));
        let requests = received.clone();
        tokio::spawn(async move {
            let mut stalled = Vec::new();
            for i in 0.. {
                let (mut stream, _) = listener.accept().await.expect("accept");
                let body = read_request(&mut stream).await;
                requests.lock().expect("requests").push(body);
                match &acts[i.min(acts.len() - 1)] {
                    Act::Answer(status, body) => reply(&mut stream, *status, "", body).await,
                    Act::Redirect => reply(&mut stream, 307, "Location: /again\r\n", "").await,
                    Act::HangUp => {}
                    Act::Stall => stalled.push(stream),
                }
            }
        });
        Self {
            endpoint: format!("http://{address}/siteverify").parse().expect("URI"),
            received,
        }
    }

    fn turnstile(&self, hostnames: &[&str]) -> Turnstile {
        let hostnames = Hostnames::parse(hostnames.iter().copied()).expect("hostnames");
        let timeouts = Timeouts {
            connect: Duration::from_secs(1),
            total: Duration::from_secs(2),
        };
        Turnstile::with(
            SECRET.to_owned(),
            hostnames,
            self.endpoint.clone(),
            timeouts,
        )
        .expect("root certificates")
    }

    fn received(&self) -> Vec<Value> {
        self.received.lock().expect("requests").clone()
    }
}

/// Reads one request and returns its JSON body.
async fn read_request(stream: &mut TcpStream) -> Value {
    let mut bytes = Vec::new();
    loop {
        let mut chunk = [0; 1024];
        let read = stream.read(&mut chunk).await.expect("read");
        assert_ne!(read, 0, "the request is incomplete");
        bytes.extend_from_slice(&chunk[..read]);
        let text = String::from_utf8_lossy(&bytes).to_lowercase();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            assert!(head.starts_with("post /siteverify http/1.1"), "{head}");
            assert!(head.contains("content-type: application/json"), "{head}");
            let (_, length) = head.split_once("content-length: ").expect("length");
            let length: usize = length.lines().next().expect("line").parse().expect("size");
            if body.len() >= length {
                let start = bytes.len() - length;
                return serde_json::from_slice(&bytes[start..]).expect("JSON");
            }
        }
    }
}

async fn reply(stream: &mut TcpStream, status: u16, headers: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 {status} X\r\nConnection: close\r\n{headers}Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    // The client may stop reading a reply that is too large.
    let _ = stream.write_all(response.as_bytes()).await;
}

fn key(n: u128) -> IdempotencyKey {
    IdempotencyKey::new(Uuid::from_u128(n))
}

fn tenant(n: u128) -> TenantId {
    TenantId::new(Uuid::from_u128(n))
}

async fn verify(
    turnstile: &Turnstile,
    key: Option<IdempotencyKey>,
) -> Result<(), VerificationError> {
    let token = VerificationToken::new(TOKEN.to_owned());
    let request = Verification {
        token: &token,
        tenant: tenant(1),
        key,
        client: Some(Ipv4Addr::new(203, 0, 113, 7).into()),
    };
    turnstile.verify(request).await
}

/// The verdict and the number of requests it took.
async fn outcome(acts: Vec<Act>) -> (Result<(), VerificationError>, usize) {
    let fake = Fake::start(acts).await;
    let verdict = verify(&fake.turnstile(&["book.example"]), None).await;
    (verdict, fake.received().len())
}

#[tokio::test]
async fn a_good_token_is_accepted_and_the_question_is_complete() {
    let fake = Fake::start(vec![answer(GOOD)]).await;
    let turnstile = fake.turnstile(&["book.example"]);
    assert_eq!(verify(&turnstile, Some(key(1))).await, Ok(()));
    let received = fake.received();
    let expected = json!({
        "secret": SECRET,
        "response": TOKEN,
        "remoteip": "203.0.113.7",
        "idempotency_key": derived_key(tenant(1), key(1), TOKEN),
    });
    assert_eq!(received, [expected]);
}

#[tokio::test]
async fn an_unknown_address_is_left_out() {
    let fake = Fake::start(vec![answer(GOOD)]).await;
    let token = VerificationToken::new(TOKEN.to_owned());
    let request = Verification {
        token: &token,
        tenant: tenant(1),
        key: None,
        client: None,
    };
    assert_eq!(fake.turnstile(&[]).verify(request).await, Ok(()));
    assert_eq!(fake.received()[0].get("remoteip"), None);
}

#[tokio::test]
async fn bad_tokens_are_rejected_without_a_second_attempt() {
    for code in ["invalid-input-response", "timeout-or-duplicate"] {
        assert_eq!(outcome(vec![refusal(code)]).await, (Err(Rejected), 1));
    }
    let elsewhere = answer(r#"{"success":true,"hostname":"evil.example"}"#);
    assert_eq!(outcome(vec![elsewhere]).await, (Err(Rejected), 1));
}

#[tokio::test]
async fn our_own_mistakes_are_not_repeated() {
    let secret = vec![refusal("invalid-input-secret")];
    assert_eq!(outcome(secret).await, (Err(Unavailable), 1));
}

#[tokio::test]
async fn a_passing_failure_gets_one_more_attempt() {
    let html = Act::Answer(200, "<html>".to_owned());
    for failure in [
        refusal("internal-error"),
        Act::Answer(502, "bad gateway".to_owned()),
        Act::HangUp,
        html,
    ] {
        let recovered = outcome(vec![failure.clone(), answer(GOOD)]).await;
        assert_eq!(recovered, (Ok(()), 2));
        assert_eq!(outcome(vec![failure]).await, (Err(Unavailable), 2));
    }
}

#[tokio::test]
async fn both_attempts_carry_the_same_idempotency_key() {
    let fake = Fake::start(vec![Act::HangUp, answer(GOOD)]).await;
    assert_eq!(verify(&fake.turnstile(&[]), None).await, Ok(()));
    let received = fake.received();
    assert_eq!(received.len(), 2);
    assert_eq!(received[0], received[1]);
}

#[tokio::test]
async fn success_with_an_error_status_and_redirects_are_not_trusted() {
    let contradictory = Act::Answer(403, GOOD.to_owned());
    assert_eq!(outcome(vec![contradictory]).await.0, Err(Unavailable));
    // Following it would reach the good answer.
    let (verdict, _) = outcome(vec![Act::Redirect, Act::Redirect, answer(GOOD)]).await;
    assert_eq!(verdict, Err(Unavailable));
    // A refusal is one whatever its status.
    let refused = json!({ "success": false, "error-codes": ["invalid-input-response"] });
    let refused = Act::Answer(400, refused.to_string());
    assert_eq!(outcome(vec![refused]).await, (Err(Rejected), 1));
}

#[tokio::test]
async fn a_reply_that_is_too_large_is_not_read() {
    let padded = format!("{}{GOOD}", " ".repeat(MAX_REPLY_BYTES));
    assert_eq!(outcome(vec![answer(&padded)]).await.0, Err(Unavailable));
}

#[tokio::test]
async fn a_silent_server_is_given_up_on() {
    let started = std::time::Instant::now();
    assert_eq!(outcome(vec![Act::Stall]).await, (Err(Unavailable), 1));
    assert!(started.elapsed() < Duration::from_secs(5));
}

/// Asks a port where nobody listens. It stays taken meanwhile, so that no
/// other test gets it.
async fn ask_a_closed_port() -> Result<(), VerificationError> {
    let socket = TcpSocket::new_v4().expect("socket");
    let any = (Ipv4Addr::LOCALHOST, 0).into();
    socket.bind(any).expect("bind");
    let address = socket.local_addr().expect("address");
    let fake = Fake {
        endpoint: format!("http://{address}/").parse().expect("URI"),
        received: Arc::default(),
    };
    verify(&fake.turnstile(&[]), None).await
}

#[tokio::test]
async fn a_closed_port_is_an_outage() {
    assert_eq!(ask_a_closed_port().await, Err(Unavailable));
}

#[test]
fn the_idempotency_key_names_the_request() {
    let first = derived_key(tenant(1), key(1), TOKEN);
    assert_eq!(first, derived_key(tenant(1), key(1), TOKEN));
    assert_eq!(first.get_version_num(), 4);
    for other in [
        derived_key(tenant(2), key(1), TOKEN),
        derived_key(tenant(1), key(2), TOKEN),
        derived_key(tenant(1), key(1), "other"),
    ] {
        assert_ne!(first, other);
    }
    let token = VerificationToken::new(TOKEN.to_owned());
    let unnamed = Verification {
        token: &token,
        tenant: tenant(1),
        key: None,
        client: None,
    };
    assert_ne!(idempotency_key(&unnamed), idempotency_key(&unnamed));
}

#[test]
fn the_real_endpoint_is_https_and_patience_is_short() {
    let turnstile =
        Turnstile::new(SECRET.to_owned(), Hostnames::default()).expect("root certificates");
    assert_eq!(turnstile.endpoint.scheme_str(), Some("https"));
    assert_eq!(turnstile.timeouts.connect, Duration::from_secs(3));
    assert_eq!(turnstile.timeouts.total, Duration::from_secs(5));
    assert!(!format!("{turnstile:?}").contains(SECRET));
}

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Write for Capture {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().expect("logs").extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn logs_name_the_problem_but_no_secret() {
    let capture = Capture::default();
    let writer = capture.clone();
    // Global: with one of its own thread, a log statement first reached by
    // another test would stay off. The other tests only add lines.
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .init();

    let echo = format!(r#"{{"success":false,"error-codes":["{SECRET}"],"x":"{TOKEN}"}}"#);
    for act in [
        answer(GOOD),
        refusal("invalid-input-secret"),
        refusal("internal-error"),
        answer(&echo),
        answer(TOKEN),
        Act::Answer(429, TOKEN.to_owned()),
        Act::Answer(502, TOKEN.to_owned()),
        Act::HangUp,
        Act::Stall,
    ] {
        let _ = outcome(vec![act]).await;
    }
    let _ = ask_a_closed_port().await;
    // Good tokens of another site, again and again.
    let elsewhere = r#"{"success":true,"hostname":"flood.example","action":"booking"}"#;
    let fake = Fake::start(vec![answer(elsewhere)]).await;
    let turnstile = fake.turnstile(&["book.example"]);
    for _ in 0..5 {
        assert_eq!(verify(&turnstile, None).await, Err(Rejected));
    }
    let logs = String::from_utf8(capture.0.lock().expect("logs").clone()).expect("UTF-8");
    for (level, problem) in [
        ("ERROR", "invalid-input-secret"),
        ("ERROR", "unknown error code"),
        ("WARN", "internal-error"),
        ("WARN", "unexpected reply (HTTP 200)"),
        ("WARN", "unexpected reply (HTTP 429)"),
        ("WARN", "server error (HTTP 502)"),
        ("WARN", "connection failed"),
        ("WARN", "connection lost"),
        ("WARN", "timeout"),
        ("WARN", "TEMPRO_TURNSTILE__HOSTNAMES"),
    ] {
        let reported = |line: &str| line.contains(level) && line.contains(problem);
        assert!(logs.lines().any(reported), "{level} {problem}: {logs}");
    }
    assert_eq!(logs.matches("flood.example").count(), 1, "throttled");
    for private in [SECRET, TOKEN, "203.0.113.7"] {
        assert!(!logs.contains(private), "{private} was logged");
    }
}
