//! A mail server for tests, on a loopback port: it answers what it is told
//! to and keeps what it receives. Also used by the tests of the binary.

#![allow(dead_code, unreachable_pub)]

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// Instead of a reply: say nothing, ever.
pub const SILENCE: &str = "silence";
/// Instead of a reply: close the connection.
pub const CLOSE: &str = "close";

/// A message somebody handed over.
#[derive(Debug, Clone)]
pub struct Received {
    pub from: String,
    pub to: String,
    pub raw: String,
}

#[derive(Debug, Default)]
struct Log {
    messages: Vec<Received>,
    /// Every command, in order.
    commands: Vec<String>,
}

/// Replies by the start of the command: `CONNECT` is the greeting and `.` the
/// end of a message. The first match counts; without one, the usual reply.
pub type Replies = &'static [(&'static str, &'static str)];

#[derive(Debug, Clone)]
pub struct SmtpServer {
    pub address: SocketAddr,
    log: Arc<Mutex<Log>>,
}

impl SmtpServer {
    pub async fn start(replies: Replies) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let server = Self {
            address: listener.local_addr().expect("address"),
            log: Arc::default(),
        };
        let log = Arc::clone(&server.log);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(serve(stream, replies, Arc::clone(&log)));
            }
        });
        server
    }

    pub fn messages(&self) -> Vec<Received> {
        self.log.lock().expect("log").messages.clone()
    }

    pub fn commands(&self) -> Vec<String> {
        self.log.lock().expect("log").commands.clone()
    }
}

async fn serve(stream: TcpStream, replies: Replies, log: Arc<Mutex<Log>>) -> Option<()> {
    let mut stream = BufReader::new(stream);
    let reply = |command: &str| {
        let scripted = replies.iter().find(|(start, _)| command.starts_with(start));
        scripted.map_or_else(|| usual(command), |(_, reply)| *reply)
    };
    let (mut from, mut to) = (String::new(), String::new());
    let mut command = "CONNECT".to_owned();
    loop {
        match reply(&command) {
            SILENCE => std::future::pending::<()>().await,
            CLOSE => return None,
            text => {
                let text = format!("{text}\r\n");
                stream.write_all(text.as_bytes()).await.ok()?;
                if text.starts_with("354") {
                    let raw = message(&mut stream).await?;
                    if reply(".").starts_with('2') {
                        let (from, to) = (from.clone(), to.clone());
                        let received = Received { from, to, raw };
                        log.lock().expect("log").messages.push(received);
                    }
                    ".".clone_into(&mut command);
                    continue;
                }
            }
        }
        command = line(&mut stream).await?;
        log.lock().expect("log").commands.push(command.clone());
        let address = command.split(['<', '>']).nth(1).unwrap_or_default();
        if command.starts_with("MAIL") {
            address.clone_into(&mut from);
        } else if command.starts_with("RCPT") {
            address.clone_into(&mut to);
        }
    }
}

fn usual(command: &str) -> &'static str {
    match command.get(..4).unwrap_or(command) {
        "CONN" => "220 test ESMTP",
        "EHLO" => "250-test\r\n250-8BITMIME\r\n250 AUTH PLAIN LOGIN",
        "AUTH" => "235 welcome",
        "DATA" => "354 go on",
        "QUIT" => "221 bye",
        _ => "250 fine",
    }
}

async fn line(stream: &mut BufReader<TcpStream>) -> Option<String> {
    let mut line = String::new();
    let read = stream.read_line(&mut line).await.ok()?;
    (read > 0).then(|| line.trim_end().to_owned())
}

async fn message(stream: &mut BufReader<TcpStream>) -> Option<String> {
    let mut raw = String::new();
    loop {
        let start = raw.len();
        if stream.read_line(&mut raw).await.ok()? == 0 {
            return None;
        }
        if &raw[start..] == ".\r\n" {
            raw.truncate(start);
            return Some(raw);
        }
        if raw[start..].starts_with('.') {
            raw.remove(start);
        }
    }
}

impl Received {
    /// The lines of the header, unfolded.
    pub fn headers(&self) -> Vec<String> {
        let (head, _) = self.raw.split_once("\r\n\r\n").expect("header");
        let head = head.replace("\r\n ", " ");
        head.split("\r\n").map(ToOwned::to_owned).collect()
    }

    /// The value of the only header with this name, encoded words decoded.
    pub fn header(&self, name: &str) -> String {
        let start = format!("{name}: ");
        let headers = self.headers();
        let mut found = headers.iter().filter_map(|line| line.strip_prefix(&start));
        let value = found.next().unwrap_or_else(|| panic!("no {name}"));
        assert_eq!(found.next(), None, "{name} twice");
        encoded_words(value)
    }

    /// The decoded content of the only part whose type starts like this.
    pub fn part(&self, content_type: &str) -> String {
        let marker = format!("Content-Type: {content_type}");
        let mut found = self.raw.match_indices(&marker);
        let (at, _) = found.next().unwrap_or_else(|| panic!("no {content_type}"));
        assert_eq!(found.next(), None, "{content_type} twice");
        let start = self.raw[..at].rfind("\r\n--").expect("boundary") + 2;
        let part = &self.raw[start..];
        let (boundary, part) = part.split_once("\r\n").expect("boundary");
        let end = part.find(&format!("\r\n{boundary}")).expect("end");
        let (head, body) = part[..end].split_once("\r\n\r\n").expect("part");
        let bytes = if head.contains("Encoding: base64") {
            base64(&body.replace("\r\n", ""))
        } else if head.contains("Encoding: quoted-printable") {
            quoted_printable(&body.replace("=\r\n", ""))
        } else {
            body.as_bytes().to_vec()
        };
        String::from_utf8(bytes).expect("UTF-8")
    }

    pub fn has_part(&self, content_type: &str) -> bool {
        self.raw.contains(&format!("Content-Type: {content_type}"))
    }
}

fn encoded_words(text: &str) -> String {
    let text = text.replace("?= =?", "?==?");
    let mut decoded = String::new();
    let mut rest = text.as_str();
    while let Some((before, word)) = rest.split_once("=?utf-8?b?") {
        let (word, after) = word.split_once("?=").expect("encoded word");
        decoded += before;
        decoded += &String::from_utf8(base64(word)).expect("UTF-8");
        rest = after;
    }
    decoded + rest
}

fn base64(text: &str) -> Vec<u8> {
    const DIGITS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let (mut bits, mut count, mut bytes) = (0_u32, 0, Vec::new());
    for digit in text.bytes().filter(|digit| *digit != b'=') {
        let value = DIGITS.iter().position(|d| *d == digit).expect("base64");
        bits = bits << 6 | u32::try_from(value).expect("a digit");
        count += 6;
        if count >= 8 {
            count -= 8;
            bytes.push(u8::try_from(bits >> count).expect("a byte"));
            bits &= (1 << count) - 1;
        }
    }
    bytes
}

fn quoted_printable(text: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        if byte == b'=' {
            let hex = [rest.next(), rest.next()].map(|digit| digit.expect("two digits"));
            let hex = std::str::from_utf8(&hex).expect("ASCII");
            bytes.push(u8::from_str_radix(hex, 16).expect("hexadecimal"));
        } else {
            bytes.push(byte);
        }
    }
    bytes
}
