//! `tempro serve`: runs the selected roles until a shutdown signal arrives.

use anyhow::Context as _;
use tempro_api::{AppState, Role, RoleSet};
use tokio::net::TcpListener;

use crate::config::Config;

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
    readiness.set(true);

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context("HTTP server failed")?;

    tracing::info!("tempro stopped");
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
