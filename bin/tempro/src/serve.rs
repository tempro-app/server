//! `tempro serve`: runs the selected roles until a shutdown signal arrives.
//!
//! Shutdown sequence: on SIGTERM / Ctrl+C `/readyz` turns unavailable, the
//! listener keeps serving for the configured drain delay (so load balancers
//! stop routing new requests), then it closes and in-flight requests get at
//! most the configured timeout to finish. A second signal at any point of
//! the drain exits immediately, and a server failure ends it at once.

use std::future::Future;
use std::io;
use std::time::Duration;

use anyhow::Context as _;
use axum::Router;
use tempro_api::{AppState, Readiness, Role, RoleSet};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::{JoinError, JoinHandle};

use crate::config::{Config, ShutdownConfig};

/// Starts the HTTP server (probes are exposed by every role) and the
/// background loops of the selected roles.
///
/// # Errors
/// Returns an error if the listener cannot be bound or the server fails.
pub(crate) async fn run(config: Config, roles: RoleSet) -> anyhow::Result<()> {
    let state = AppState::new(env!("CARGO_PKG_VERSION"), roles);
    let readiness = state.readiness();
    let app = tempro_api::router(state);

    for role in roles.iter().filter(|r| *r != Role::Api) {
        tracing::warn!(%role, "role selected but not implemented yet");
    }

    let listener = TcpListener::bind(config.listen)
        .await
        .with_context(|| format!("binding {}", config.listen))?;
    tracing::info!(listen = %config.listen, %roles, "tempro started");

    serve_until(
        listener,
        app,
        readiness,
        ShutdownSettings::from(&config.shutdown),
        shutdown_signal,
    )
    .await?;

    tracing::info!("tempro stopped");
    Ok(())
}

/// Timing of the graceful shutdown as [`Duration`]s.
///
/// [`ShutdownConfig`] keeps whole seconds because that is what operators
/// write in files and environment variables; this type decouples the
/// shutdown logic from that representation so tests can use milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ShutdownSettings {
    /// Time to keep serving after readiness turns off.
    pub(crate) drain_delay: Duration,
    /// Upper bound for in-flight requests once the listener closes.
    pub(crate) timeout: Duration,
}

impl From<&ShutdownConfig> for ShutdownSettings {
    fn from(config: &ShutdownConfig) -> Self {
        Self {
            drain_delay: config.drain_delay(),
            timeout: config.timeout(),
        }
    }
}

/// Serves `app` on `listener`, ready until the first future returned by
/// `signals` completes, then drains as described in the module
/// documentation.
///
/// # Errors
/// Returns an error if the HTTP server fails.
pub(crate) async fn serve_until<S, F>(
    listener: TcpListener,
    app: Router,
    readiness: Readiness,
    settings: ShutdownSettings,
    signals: S,
) -> anyhow::Result<()>
where
    S: FnMut() -> F + Send,
    F: Future<Output = ()> + Send,
{
    let (close_tx, close_rx) = oneshot::channel::<()>();
    let server = tokio::spawn(
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                // An error only means the sender was dropped: close as well.
                let _ = close_rx.await;
            })
            .into_future(),
    );
    supervise(server, close_tx, readiness, settings, signals).await
}

/// Drives the shutdown sequence of an already running `server`, which stops
/// accepting connections once `close` fires.
async fn supervise<S, F>(
    mut server: JoinHandle<io::Result<()>>,
    close: oneshot::Sender<()>,
    readiness: Readiness,
    settings: ShutdownSettings,
    mut signals: S,
) -> anyhow::Result<()>
where
    S: FnMut() -> F + Send,
    F: Future<Output = ()> + Send,
{
    readiness.set(true);

    tokio::select! {
        result = &mut server => {
            readiness.set(false);
            return server_outcome(result);
        }
        () = signals() => {}
    }

    readiness.set(false);
    tracing::info!(
        drain_delay = ?settings.drain_delay,
        "shutting down: readiness is off, draining (signal again to exit now)"
    );
    // A second signal skips whatever is left of the drain.
    let forced = signals();
    tokio::pin!(forced);

    tokio::select! {
        // The server failed (or stopped) while draining: report it now.
        result = &mut server => return server_outcome(result),
        () = &mut forced => {
            force_exit(&server);
            return Ok(());
        }
        () = tokio::time::sleep(settings.drain_delay) => {}
    }
    // The receiver only disappears if the server already stopped.
    let _ = close.send(());

    tokio::select! {
        result = &mut server => server_outcome(result),
        () = &mut forced => {
            force_exit(&server);
            Ok(())
        }
        () = tokio::time::sleep(settings.timeout) => {
            server.abort();
            tracing::warn!(
                timeout = ?settings.timeout,
                "graceful shutdown timed out; dropping remaining connections"
            );
            Ok(())
        }
    }
}

/// Stops the server at once, dropping open connections. Not an error: the
/// operator asked for it.
fn force_exit(server: &JoinHandle<io::Result<()>>) {
    server.abort();
    tracing::warn!("second shutdown signal received; exiting immediately");
}

/// Maps the result of the server task to the result of `serve`.
fn server_outcome(result: Result<io::Result<()>, JoinError>) -> anyhow::Result<()> {
    result
        .context("HTTP server task failed")?
        .context("HTTP server failed")
}

async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(err) = tokio::signal::ctrl_c().await {
            tracing::error!(%err, "cannot listen for Ctrl+C");
        }
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(err) => tracing::error!(%err, "cannot listen for SIGTERM"),
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
    tracing::info!("shutdown signal received");
}

#[cfg(test)]
mod tests {
    use std::pin::Pin;
    use std::sync::Arc;

    use axum::routing::get;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;
    use tokio::sync::Notify;
    use tokio::time::{Instant, sleep, timeout};

    use super::*;

    type Signal = Pin<Box<dyn Future<Output = ()> + Send>>;

    /// A signal source whose futures complete, one per call, on each
    /// `notify_one` of `trigger` (a permit is kept if nobody waits yet).
    fn signals(trigger: &Arc<Notify>) -> impl FnMut() -> Signal + Send + use<> {
        let trigger = Arc::clone(trigger);
        move || {
            let trigger = Arc::clone(&trigger);
            Box::pin(async move { trigger.notified().await })
        }
    }

    async fn wait_until(mut condition: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if condition() {
                return true;
            }
            sleep(Duration::from_millis(5)).await;
        }
        false
    }

    fn shutdown(drain_delay_ms: u64, timeout_ms: u64) -> ShutdownSettings {
        ShutdownSettings {
            drain_delay: Duration::from_millis(drain_delay_ms),
            timeout: Duration::from_millis(timeout_ms),
        }
    }

    async fn get_status_line(address: std::net::SocketAddr) -> String {
        let mut client = TcpStream::connect(address).await.expect("connect");
        client
            .write_all(b"GET / HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n")
            .await
            .expect("send request");
        let mut response = Vec::new();
        timeout(Duration::from_secs(5), client.read_to_end(&mut response))
            .await
            .expect("response arrives")
            .expect("read response");
        String::from_utf8_lossy(&response)
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned()
    }

    #[test]
    fn settings_come_from_the_configuration() {
        let settings = ShutdownSettings::from(&ShutdownConfig {
            drain_delay_secs: 3,
            timeout_secs: 9,
        });
        assert_eq!(settings.drain_delay, Duration::from_secs(3));
        assert_eq!(settings.timeout, Duration::from_secs(9));
    }

    #[tokio::test]
    async fn the_listener_keeps_serving_during_the_drain_delay() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let address = listener.local_addr().expect("bound address");
        let app = Router::new().route("/", get(|| async { "ok" }));
        let readiness = Readiness::default();
        let trigger = Arc::new(Notify::new());
        let server = tokio::spawn(serve_until(
            listener,
            app,
            readiness.clone(),
            shutdown(10_000, 1_000),
            signals(&trigger),
        ));

        assert!(wait_until(|| readiness.is_ready()).await, "never ready");
        trigger.notify_one();
        assert!(wait_until(|| !readiness.is_ready()).await, "still ready");

        // Readiness is off, yet a new connection is still accepted and served.
        assert_eq!(get_status_line(address).await, "HTTP/1.1 200 OK");
        assert!(!server.is_finished(), "still draining");
        server.abort();
    }

    #[tokio::test]
    async fn the_listener_closes_after_the_drain_delay() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let readiness = Readiness::default();
        let trigger = Arc::new(Notify::new());
        let server = tokio::spawn(serve_until(
            listener,
            Router::new(),
            readiness.clone(),
            shutdown(100, 1_000),
            signals(&trigger),
        ));

        assert!(wait_until(|| readiness.is_ready()).await, "never ready");
        trigger.notify_one();
        let result = timeout(Duration::from_secs(5), server)
            .await
            .expect("shutdown completes")
            .expect("task does not panic");
        assert!(result.is_ok());
        assert!(!readiness.is_ready());
    }

    #[tokio::test]
    async fn a_second_signal_stops_the_drain_immediately() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let readiness = Readiness::default();
        let trigger = Arc::new(Notify::new());
        let server = tokio::spawn(serve_until(
            listener,
            Router::new(),
            readiness.clone(),
            shutdown(30_000, 30_000),
            signals(&trigger),
        ));

        assert!(wait_until(|| readiness.is_ready()).await, "never ready");
        trigger.notify_one();
        assert!(wait_until(|| !readiness.is_ready()).await, "still ready");
        trigger.notify_one();

        let result = timeout(Duration::from_secs(2), server)
            .await
            .expect("a second signal ends the drain")
            .expect("task does not panic");
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn a_server_failure_during_the_drain_is_reported_immediately() {
        let readiness = Readiness::default();
        let trigger = Arc::new(Notify::new());
        trigger.notify_one();
        let (close_tx, _close_rx) = oneshot::channel::<()>();
        let failing_server = tokio::spawn(async {
            sleep(Duration::from_millis(50)).await;
            Err(io::Error::other("boom"))
        });

        let result = timeout(
            Duration::from_secs(2),
            supervise(
                failing_server,
                close_tx,
                readiness.clone(),
                shutdown(30_000, 30_000),
                signals(&trigger),
            ),
        )
        .await
        .expect("the failure ends the drain");
        let err = result.expect_err("the failure is reported");
        assert!(format!("{err:#}").contains("boom"), "{err:#}");
        assert!(!readiness.is_ready());
    }

    #[tokio::test]
    async fn shutdown_is_bounded_by_the_timeout() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let address = listener.local_addr().expect("bound address");
        let app = Router::new().route("/hang", get(std::future::pending::<()>));
        let readiness = Readiness::default();
        let trigger = Arc::new(Notify::new());
        let server = tokio::spawn(serve_until(
            listener,
            app,
            readiness.clone(),
            shutdown(0, 200),
            signals(&trigger),
        ));
        assert!(wait_until(|| readiness.is_ready()).await, "never ready");

        // A request that never completes keeps the connection open.
        let mut client = TcpStream::connect(address).await.expect("connect");
        client
            .write_all(b"GET /hang HTTP/1.1\r\nHost: test\r\n\r\n")
            .await
            .expect("send request");
        sleep(Duration::from_millis(50)).await;

        trigger.notify_one();
        let result = timeout(Duration::from_secs(5), server)
            .await
            .expect("shutdown gives up after its timeout")
            .expect("task does not panic");
        assert!(result.is_ok());
    }
}
