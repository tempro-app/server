//! The real binary with demo data, for the tests that talk to it over HTTP.

#![allow(dead_code, unreachable_pub)]

use std::fs::File;
use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use serde_json::Value;
use uuid::Uuid;

/// A running server; stopped, and its directory removed, on drop.
pub struct Server {
    process: Child,
    address: SocketAddr,
    pub dir: PathBuf,
}

impl Server {
    pub fn start(database: &[(&str, &str)]) -> Self {
        let dir = std::env::temp_dir().join(format!("tempro-serve-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        // Free right now: the server binds it again a moment later.
        let address = TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .expect("port");
        let logs = File::create(dir.join("logs")).expect("log file");
        let mut command = Command::new(env!("CARGO_BIN_EXE_tempro"));
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("TEMPRO_") {
                command.env_remove(name);
            }
        }
        let process = command
            .current_dir(&dir)
            .envs(database.iter().copied())
            .env("TEMPRO_LISTEN", address.to_string())
            .env("TEMPRO_SEED_DEMO", "true")
            .env("RUST_LOG", "trace")
            .arg("serve")
            .stdout(logs.try_clone().expect("log file"))
            .stderr(logs)
            .spawn()
            .expect("run tempro");
        let server = Self {
            process,
            address,
            dir,
        };
        let started = Instant::now();
        while server.try_send("GET", "/readyz", None, None).map(|r| r.0) != Some(200) {
            let waited = started.elapsed();
            assert!(waited < Duration::from_mins(1), "{}", server.logs());
            std::thread::sleep(Duration::from_millis(50));
        }
        server
    }

    pub fn logs(&self) -> String {
        std::fs::read_to_string(self.dir.join("logs")).expect("logs")
    }

    pub fn try_send(
        &self,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: Option<&Value>,
    ) -> Option<(u16, Value)> {
        self.try_send_with(method, path, "", token, body)
    }

    /// `headers` are complete lines.
    pub fn try_send_with(
        &self,
        method: &str,
        path: &str,
        headers: &str,
        token: Option<&str>,
        body: Option<&Value>,
    ) -> Option<(u16, Value)> {
        let (status, body) = self.try_send_raw(method, path, headers, token, body)?;
        Some((status, serde_json::from_str(&body).ok()?))
    }

    pub fn try_send_raw(
        &self,
        method: &str,
        path: &str,
        headers: &str,
        token: Option<&str>,
        body: Option<&Value>,
    ) -> Option<(u16, String)> {
        let (status, _, body) = self.exchange(method, path, headers, token, body)?;
        Some((status, body))
    }

    /// The status, the headers and the body.
    pub fn exchange(
        &self,
        method: &str,
        path: &str,
        headers: &str,
        token: Option<&str>,
        body: Option<&Value>,
    ) -> Option<(u16, String, String)> {
        let mut stream = TcpStream::connect(self.address).ok()?;
        let token = token.map_or(String::new(), |t| format!("Authorization: Bearer {t}\r\n"));
        let body = body.map(Value::to_string).unwrap_or_default();
        // In one write: the server may answer without reading the body, and what
        // arrives after it closed resets the connection and loses the answer.
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n{headers}{token}\
             Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).ok()?;
        let mut response = String::new();
        stream.read_to_string(&mut response).ok()?;
        let status = response.split(' ').nth(1)?.parse().ok()?;
        let (headers, body) = response.split_once("\r\n\r\n")?;
        Some((status, headers.to_owned(), body.to_owned()))
    }

    #[track_caller]
    pub fn send(
        &self,
        (method, path): (&str, &str),
        token: Option<&str>,
        body: Option<&Value>,
        expected: u16,
    ) -> Value {
        let path = format!("/v1/businesses/demo{path}");
        let (status, body) = self
            .try_send(method, &path, token, body)
            .expect("a response");
        assert_eq!(status, expected, "{method} {path}: {body}");
        body
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
