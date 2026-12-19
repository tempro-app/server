//! `tempro` command-line entry point.

mod cli;
mod config;
mod database;
mod demo;
mod serve;
mod telemetry;

use clap::Parser;

use crate::cli::{Cli, Command};
use crate::config::Config;
use crate::database::Migrations;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let config = Config::load(cli.config.as_deref())?;
    telemetry::init(&config.log);

    match cli.command {
        Command::Serve { roles } => {
            let migrations = if config.migrate_on_start {
                Migrations::Apply
            } else {
                Migrations::Skip
            };
            // The API does not use the store yet: prepare the database (and
            // fail fast when it is unreachable), then release it.
            let db = database::open(&config, migrations).await?;
            if config.seed_demo {
                db.seed_demo().await?;
            }
            db.close().await;
            serve::run(config, roles).await
        }
        Command::Migrate => {
            database::open(&config, Migrations::Apply)
                .await?
                .close()
                .await;
            Ok(())
        }
        Command::SeedDemo => {
            let db = database::open(&config, Migrations::Apply).await?;
            db.seed_demo().await?;
            db.close().await;
            Ok(())
        }
    }
}
