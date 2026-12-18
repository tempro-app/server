//! `tempro serve`: runs the selected roles until a shutdown signal arrives.
//!
//! Shutdown sequence: on SIGTERM / Ctrl+C `/readyz` turns unavailable, the
//! listener keeps serving for the configured drain delay (so load balancers
//! stop routing new requests), then it closes and in-flight requests get at
//! most the configured timeout to finish.

use std::future::Future;
use std::time::Duration;

use anyhow::Context as _;
use axum::Router;
use tempro_api::{AppState, Readiness, Role, RoleSet};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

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
        shutdown_signal(),
    )
    .await?;

    tracing::info!("tempro stopped");
    Ok(())
}

/// Timing of the graceful shutdown.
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

/// Serves `app` on `listener`, ready until `signal` completes, then drains
/// as described in the module documentation.
///
/// # Errors
/// Returns an error if the HTTP server fails.
pub(crate) async fn serve_until(
    listener: TcpListener,
    app: Router,
    readiness: Readiness,
    settings: ShutdownSettings,
    signal: impl Future<Output = ()> + Send,
) -> anyhow::Result<()> {
    let (close_tx, close_rx) = oneshot::channel::<()>();
    let mut server = tokio::spawn(
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                // An error only means the sender was dropped: close as well.
                let _ = close_rx.await;
            })
            .into_future(),
    );
    readiness.set(true);

    tokio::select! {
        result = &mut server => {
            readiness.set(false);
            return result.context("HTTP server task failed")?.context("HTTP server failed");
        }
        () = signal => {}
    }

    readiness.set(false);
    tracing::info!(
        drain_delay = ?settings.drain_delay,
        "shutting down: readiness is off, draining"
    );
    tokio::time::sleep(settings.drain_delay).await;
    // The receiver only disappears if the server already stopped.
    let _ = close_tx.send(());

    if let Ok(result) = tokio::time::timeout(settings.timeout, &mut server).await {
        return result
            .context("HTTP server task failed")?
            .context("HTTP server failed");
    }
    server.abort();
    tracing::warn!(
        timeout = ?settings.timeout,
        "graceful shutdown timed out; dropping remaining connections"
    );
    Ok(())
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
    use std::time::Duration;

    use axum::Router;
    use axum::routing::get;
    use tempro_api::Readiness;
    use tokio::io::AsyncWriteExt;
    use tokio::net::{TcpListener, TcpStream};
    use tokio::sync::oneshot;
    use tokio::time::{Instant, sleep, timeout};

    use super::*;
    use crate::config::ShutdownConfig;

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
    async fn readiness_turns_off_before_the_listener_closes() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let readiness = Readiness::default();
        let (signal_tx, signal_rx) = oneshot::channel::<()>();
        let server = tokio::spawn(serve_until(
            listener,
            Router::new(),
            readiness.clone(),
            shutdown(300, 1_000),
            async move {
                let _ = signal_rx.await;
            },
        ));

        assert!(wait_until(|| readiness.is_ready()).await, "never ready");
        signal_tx
            .send(())
            .expect("server is waiting for the signal");
        assert!(wait_until(|| !readiness.is_ready()).await, "still ready");
        // Still draining: the listener stays open during the drain delay.
        assert!(!server.is_finished());

        let result = timeout(Duration::from_secs(5), server)
            .await
            .expect("shutdown completes")
            .expect("task does not panic");
        assert!(result.is_ok());
        assert!(!readiness.is_ready());
    }

    #[tokio::test]
    async fn shutdown_is_bounded_by_the_timeout() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let address = listener.local_addr().expect("bound address");
        let app = Router::new().route("/hang", get(std::future::pending::<()>));
        let readiness = Readiness::default();
        let (signal_tx, signal_rx) = oneshot::channel::<()>();
        let server = tokio::spawn(serve_until(
            listener,
            app,
            readiness.clone(),
            shutdown(0, 200),
            async move {
                let _ = signal_rx.await;
            },
        ));
        assert!(wait_until(|| readiness.is_ready()).await, "never ready");

        // A request that never completes keeps the connection open.
        let mut client = TcpStream::connect(address).await.expect("connect");
        client
            .write_all(b"GET /hang HTTP/1.1\r\nHost: test\r\n\r\n")
            .await
            .expect("send request");
        sleep(Duration::from_millis(50)).await;

        signal_tx
            .send(())
            .expect("server is waiting for the signal");
        let result = timeout(Duration::from_secs(5), server)
            .await
            .expect("shutdown gives up after its timeout")
            .expect("task does not panic");
        assert!(result.is_ok());
    }
}
