//! A network between the store and PostgreSQL that fails on demand.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

pub struct Faults {
    /// Cut the connection instead of passing on the answer to a `COMMIT`.
    pub cut_commits: AtomicBool,
    /// Connections go silent once clients sent this many more messages.
    pub silent_after: AtomicUsize,
}

/// `url` through `proxy`, and the server it names.
pub fn through(url: &str, proxy: SocketAddr) -> (String, String) {
    let (credentials, rest) = url.rsplit_once('@').expect("credentials");
    let (server, database) = rest.split_once('/').expect("database");
    (format!("{credentials}@{proxy}/{database}"), server.into())
}

pub fn forward(listener: TcpListener, server: String) -> Arc<Faults> {
    let faults = Arc::new(Faults {
        cut_commits: AtomicBool::new(false),
        silent_after: AtomicUsize::new(usize::MAX),
    });
    let shared = Arc::clone(&faults);
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            let server = TcpStream::connect(&server).await.expect("server");
            tokio::spawn(pump(client, server, Arc::clone(&shared)));
        }
    });
    faults
}

async fn pump(mut client: TcpStream, mut server: TcpStream, faults: Arc<Faults>) {
    let (mut sent, mut answer) = (vec![0; 65536], vec![0; 65536]);
    let mut silent = false;
    loop {
        tokio::select! {
            Ok(n @ 1..) = client.read(&mut sent) => {
                let left = |n: usize| n.checked_sub(1);
                silent |= faults.silent_after.fetch_update(SeqCst, SeqCst, left).is_err();
                if silent {
                    continue;
                }
                let _ = server.write_all(&sent[..n]).await;
                let commit = sent[..n].windows(6).any(|word| word == b"COMMIT");
                if commit && faults.cut_commits.load(SeqCst) {
                    let _ = server.read(&mut answer).await;
                    return;
                }
            }
            Ok(n @ 1..) = server.read(&mut answer) => {
                let _ = client.write_all(&answer[..n]).await;
            }
            else => return,
        }
    }
}
