//! `tempro serve`: runs the selected roles until a shutdown signal arrives.
//!
//! Shutdown sequence: on SIGTERM / Ctrl+C `/readyz` turns unavailable, the
//! listener keeps serving for the configured drain delay (so load balancers
//! stop routing new requests), then it closes and in-flight requests get at
//! most the configured timeout to finish. A second signal at any point of
//! the drain exits immediately, and a server failure ends it at once. The
//! `worker` role follows the same signals (see [`crate::worker`]).

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use axum::Router;
use tempro_api::{
    AppState, BusinessApi, BusinessStore, PanelStore, Protection, PublicUrl, Readiness, Role,
    RoleSet,
};
use tempro_core::{BookingEmailStore, JobQueue};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};
use tokio::task::{JoinError, JoinHandle};

use crate::config::{Config, ShutdownConfig};
use crate::database::Database;
use crate::mail::Mail;
use crate::panel;
use crate::system::{SystemClock, SystemEntropy};
use crate::worker;

/// What the configuration turns on.
pub(crate) struct Features {
    /// Limits and verification of the public booking API.
    pub(crate) protection: Protection,
    /// The address visitors open the server at.
    pub(crate) public_url: Option<PublicUrl>,
    /// The mail server. The API only leaves emails in the queue with it.
    pub(crate) mail: Option<Mail>,
}

/// Starts the HTTP server over the open database: probes in every role, the
/// public booking API and that of the panel in the `api` role, the job queue in the `worker` role.
///
/// # Errors
/// Returns an error if the listener cannot be bound or the server fails.
pub(crate) async fn run(
    config: Config,
    roles: RoleSet,
    db: &Database,
    features: Features,
) -> anyhow::Result<()> {
    match db {
        Database::Sqlite(store) => run_over(config, roles, store.clone(), features).await,
        Database::Postgres(store) => run_over(config, roles, store.clone(), features).await,
    }
}

async fn run_over<S: BusinessStore + PanelStore + BookingEmailStore + JobQueue>(
    config: Config,
    roles: RoleSet,
    store: S,
    features: Features,
) -> anyhow::Result<()> {
    let state = AppState::new(env!("CARGO_PKG_VERSION"), roles);
    let readiness = state.readiness();
    let settings = ShutdownSettings::from(&config.shutdown);
    let worker = roles
        .contains(Role::Worker)
        .then(|| worker::build(store.clone(), features.mail.clone(), settings))
        .transpose()?;
    if roles.contains(Role::Api) {
        panel::explain(&features);
    }
    let app = app(state, store, features);

    let implemented = [Role::Api, Role::Worker];
    for role in roles.iter().filter(|r| !implemented.contains(r)) {
        tracing::warn!(%role, "role selected but not implemented yet");
    }

    let listener = TcpListener::bind(config.listen)
        .await
        .with_context(|| format!("binding {}", config.listen))?;
    tracing::info!(listen = %config.listen, %roles, "tempro started");

    let signals = shutdown_signals();
    if let Some(worker) = worker {
        let (to_server, server_signals) = mpsc::unbounded_channel();
        let server = serve_until(listener, app, readiness, settings, server_signals);
        worker::run_beside(server, to_server, signals, |stop| {
            worker.run(async move {
                // The sender only disappears together with the server.
                let _ = stop.await;
            })
        })
        .await?;
    } else {
        serve_until(listener, app, readiness, settings, signals).await?;
    }

    tracing::info!("tempro stopped");
    Ok(())
}

fn app<S: BusinessStore + PanelStore>(state: AppState, store: S, features: Features) -> Router {
    let panel = panel::build(store.clone(), &features);
    let (clock, entropy) = (Arc::new(SystemClock), Arc::new(SystemEntropy));
    let mut api = BusinessApi::new(store, clock, entropy, features.protection);
    if let Some(url) = features.public_url {
        api = api.with_public_url(url);
    }
    if features.mail.is_some() {
        api = api.with_emails();
    }
    tempro_api::router_with_panel(state, api, panel)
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

/// Serves `app` on `listener`, ready until the first message arrives on
/// `signals`, then drains as described in the module documentation.
///
/// `signals` is a single subscription created before serving starts, so a
/// second signal that arrives right after the first one is queued rather
/// than lost. A closed channel means no further signal will ever arrive.
///
/// # Errors
/// Returns an error if the HTTP server fails.
pub(crate) async fn serve_until(
    listener: TcpListener,
    app: Router,
    readiness: Readiness,
    settings: ShutdownSettings,
    signals: mpsc::UnboundedReceiver<()>,
) -> anyhow::Result<()> {
    let (close_tx, close_rx) = oneshot::channel::<()>();
    // The rate limit needs the address of whoever connects.
    let app = app.into_make_service_with_connect_info::<SocketAddr>();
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
async fn supervise(
    mut server: JoinHandle<io::Result<()>>,
    close: oneshot::Sender<()>,
    readiness: Readiness,
    settings: ShutdownSettings,
    mut signals: mpsc::UnboundedReceiver<()>,
) -> anyhow::Result<()> {
    readiness.set(true);

    tokio::select! {
        result = &mut server => {
            readiness.set(false);
            return server_outcome(result);
        }
        () = next_signal(&mut signals) => {}
    }

    readiness.set(false);
    tracing::info!(
        drain_delay = ?settings.drain_delay,
        "shutting down: readiness is off, draining (signal again to exit now)"
    );
    // A second signal skips whatever is left of the drain.
    let forced = next_signal(&mut signals);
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

/// Waits for the next signal on `signals`; never completes once the channel
/// is closed (no source left), so a closed channel cannot trigger shutdown.
pub(crate) async fn next_signal(signals: &mut mpsc::UnboundedReceiver<()>) {
    if signals.recv().await.is_none() {
        std::future::pending::<()>().await;
    }
}

/// Subscribes once to the OS shutdown signals (SIGTERM and SIGINT on Unix,
/// Ctrl+C on Windows) and forwards every occurrence to the returned channel.
///
/// The OS listeners are registered here, before serving starts, and reused
/// for every signal, so none is lost between the first and the second one.
/// Must be called from within the Tokio runtime.
fn shutdown_signals() -> mpsc::UnboundedReceiver<()> {
    let (sender, receiver) = mpsc::unbounded_channel();

    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        for (kind, name) in [
            (SignalKind::terminate(), "SIGTERM"),
            (SignalKind::interrupt(), "SIGINT"),
        ] {
            match signal(kind) {
                Ok(mut stream) => {
                    let sender = sender.clone();
                    tokio::spawn(async move {
                        while stream.recv().await.is_some() {
                            tracing::info!(signal = name, "shutdown signal received");
                            if sender.send(()).is_err() {
                                break;
                            }
                        }
                    });
                }
                Err(err) => tracing::error!(%err, signal = name, "cannot listen for signal"),
            }
        }
    }

    #[cfg(windows)]
    match tokio::signal::windows::ctrl_c() {
        Ok(mut stream) => {
            let sender = sender.clone();
            tokio::spawn(async move {
                while stream.recv().await.is_some() {
                    tracing::info!(signal = "Ctrl+C", "shutdown signal received");
                    if sender.send(()).is_err() {
                        break;
                    }
                }
            });
        }
        Err(err) => tracing::error!(%err, "cannot listen for Ctrl+C"),
    }

    drop(sender);
    receiver
}

#[cfg(test)]
mod tests {
    use axum::extract::ConnectInfo;
    use axum::routing::get;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;
    use tokio::time::{Instant, sleep, timeout};

    use super::*;

    /// A signal source fed by the returned sender, one signal per message.
    fn signals() -> (mpsc::UnboundedSender<()>, mpsc::UnboundedReceiver<()>) {
        mpsc::unbounded_channel()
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
        let (trigger, receiver) = signals();
        let server = tokio::spawn(serve_until(
            listener,
            app,
            readiness.clone(),
            shutdown(10_000, 1_000),
            receiver,
        ));

        assert!(wait_until(|| readiness.is_ready()).await, "never ready");
        trigger.send(()).expect("signal");
        assert!(wait_until(|| !readiness.is_ready()).await, "still ready");

        // Readiness is off, yet a new connection is still accepted and served.
        assert_eq!(get_status_line(address).await, "HTTP/1.1 200 OK");
        assert!(!server.is_finished(), "still draining");
        server.abort();
    }

    #[tokio::test]
    async fn requests_carry_the_address_of_the_peer() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let address = listener.local_addr().expect("bound address");
        let app = Router::new().route(
            "/",
            get(async |ConnectInfo(peer): ConnectInfo<SocketAddr>| {
                assert!(peer.ip().is_loopback(), "{peer}");
            }),
        );
        let (_trigger, receiver) = signals();
        let settings = shutdown(0, 0);
        let server = serve_until(listener, app, Readiness::default(), settings, receiver);
        let server = tokio::spawn(server);
        assert_eq!(get_status_line(address).await, "HTTP/1.1 200 OK");
        server.abort();
    }

    #[tokio::test]
    async fn the_listener_closes_after_the_drain_delay() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let readiness = Readiness::default();
        let (trigger, receiver) = signals();
        let server = tokio::spawn(serve_until(
            listener,
            Router::new(),
            readiness.clone(),
            shutdown(100, 1_000),
            receiver,
        ));

        assert!(wait_until(|| readiness.is_ready()).await, "never ready");
        trigger.send(()).expect("signal");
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
        let (trigger, receiver) = signals();
        let server = tokio::spawn(serve_until(
            listener,
            Router::new(),
            readiness.clone(),
            shutdown(30_000, 30_000),
            receiver,
        ));

        assert!(wait_until(|| readiness.is_ready()).await, "never ready");
        trigger.send(()).expect("signal");
        assert!(wait_until(|| !readiness.is_ready()).await, "still ready");
        trigger.send(()).expect("signal");

        let result = timeout(Duration::from_secs(2), server)
            .await
            .expect("a second signal ends the drain")
            .expect("task does not panic");
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn two_signals_delivered_back_to_back_force_exit() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let readiness = Readiness::default();
        // Both signals arrive before `supervise` waits for the second one:
        // the subscription created up front must keep both.
        let (trigger, receiver) = signals();
        trigger.send(()).expect("first signal");
        trigger.send(()).expect("second signal");

        let result = timeout(
            Duration::from_secs(2),
            serve_until(
                listener,
                Router::new(),
                readiness.clone(),
                shutdown(30_000, 30_000),
                receiver,
            ),
        )
        .await
        .expect("the second signal ends the drain");
        assert!(result.is_ok());
        assert!(!readiness.is_ready());
    }

    #[tokio::test]
    async fn a_closed_signal_source_never_triggers_shutdown() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let readiness = Readiness::default();
        let (trigger, receiver) = signals();
        drop(trigger);
        let server = tokio::spawn(serve_until(
            listener,
            Router::new(),
            readiness.clone(),
            shutdown(0, 0),
            receiver,
        ));

        assert!(wait_until(|| readiness.is_ready()).await, "never ready");
        sleep(Duration::from_millis(100)).await;
        assert!(readiness.is_ready(), "a closed source is not a signal");
        assert!(!server.is_finished());
        server.abort();
    }

    #[tokio::test]
    async fn a_server_failure_during_the_drain_is_reported_immediately() {
        let readiness = Readiness::default();
        let (trigger, receiver) = signals();
        trigger.send(()).expect("signal");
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
                receiver,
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
        let (trigger, receiver) = signals();
        let server = tokio::spawn(serve_until(
            listener,
            app,
            readiness.clone(),
            shutdown(0, 200),
            receiver,
        ));
        assert!(wait_until(|| readiness.is_ready()).await, "never ready");

        // A request that never completes keeps the connection open.
        let mut client = TcpStream::connect(address).await.expect("connect");
        client
            .write_all(b"GET /hang HTTP/1.1\r\nHost: test\r\n\r\n")
            .await
            .expect("send request");
        sleep(Duration::from_millis(50)).await;

        trigger.send(()).expect("signal");
        let result = timeout(Duration::from_secs(5), server)
            .await
            .expect("shutdown gives up after its timeout")
            .expect("task does not panic");
        assert!(result.is_ok());
    }
}
