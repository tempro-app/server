//! `tempro` command-line entry point.

mod cli;
mod config;
mod serve;
mod telemetry;

use clap::Parser;

use crate::cli::{Cli, Command};
use crate::config::Config;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let config = Config::load(cli.config.as_deref())?;
    telemetry::init(&config.log);

    match cli.command {
        Command::Serve { roles } => serve::run(config, roles).await,
        Command::Migrate => {
            let backend: tempro_storage::Backend = config.database_url.expose().parse()?;
            tracing::info!(?backend, "no migrations defined yet; nothing to do");
            Ok(())
        }
    }
}
