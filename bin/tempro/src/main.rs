//! `tempro` command-line entry point.

mod cli;
mod config;
mod database;
mod demo;
mod mail;
mod owner;
mod panel;
mod protection;
mod public_url;
mod serve;
mod system;
mod telemetry;
mod worker;

use std::io::Write as _;

#[cfg(not(panic = "unwind"))]
compile_error!("the API and the worker contain panics, which needs panic = \"unwind\"");

use clap::Parser;
use tempro_core::PreviousOwner;

use crate::cli::{Cli, Command, OwnerAction};
use crate::config::Config;
use crate::database::Migrations;
use crate::serve::Features;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let config = Config::load(cli.config.as_deref())?;
    if matches!(cli.command, Command::SchemaVersion) {
        // Before the logs start: they go to stdout too, which must hold only
        // the number.
        let version = database::schema_version(&config)?;
        writeln!(std::io::stdout(), "{version}")?;
        return Ok(());
    }
    telemetry::init(&config.log);

    match cli.command {
        Command::Serve { roles } => {
            // Before the migrations: they would keep the previous binary from
            // starting again when a setting stops this one.
            let protection = protection::build(&config)?;
            let public_url = public_url::build(&config)?;
            let mail = mail::build(&config, public_url.as_ref())?;
            let features = Features {
                protection,
                public_url,
                mail,
            };
            let migrations = if config.migrate_on_start {
                Migrations::Apply
            } else {
                Migrations::Skip
            };
            // Fails fast when the database is unreachable.
            let db = database::open(&config, migrations).await?;
            if config.seed_demo {
                db.seed_demo().await?;
            }
            let served = serve::run(config, roles, &db, features).await;
            db.close().await;
            served
        }
        Command::SchemaVersion => unreachable!("handled above"),
        Command::Migrate {
            down_to: Some(target),
        } => database::revert(&config, target).await,
        Command::Migrate { down_to: None } => {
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
        Command::Owner {
            action: OwnerAction::Add { business, email },
        } => {
            // The schema is a matter of the server and of `migrate`.
            let db = database::open(&config, Migrations::Skip).await?;
            let added = db.add_owner(&business, &email).await;
            db.close().await;
            added
        }
        Command::Owner {
            action:
                OwnerAction::Transfer {
                    business,
                    email,
                    remove_previous,
                },
        } => {
            let previous = if remove_previous {
                PreviousOwner::Leaves
            } else {
                PreviousOwner::Admin
            };
            // Before anything changes: they may be incomplete.
            let emails = mail::is_set(&config)?;
            let db = database::open(&config, Migrations::Skip).await?;
            let done = db.transfer(&business, &email, previous, emails).await;
            db.close().await;
            done
        }
    }
}
