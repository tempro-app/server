//! Command-line interface definition.

use std::path::PathBuf;

use clap::{Parser, Subcommand};
use tempro_api::RoleSet;

/// tempro: open-source booking platform for hair salons and barbershops.
#[derive(Debug, Parser)]
#[command(name = "tempro", version, about, long_about = None)]
pub(crate) struct Cli {
    /// Optional TOML configuration file. Environment variables (`TEMPRO_*`)
    /// override values from the file.
    #[arg(long, global = true, env = "TEMPRO_CONFIG")]
    pub(crate) config: Option<PathBuf>,

    #[command(subcommand)]
    pub(crate) command: Command,
}

#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    /// Run the server with one or more roles.
    Serve {
        /// Comma-separated roles: all, api, realtime, worker, hub.
        #[arg(long = "role", default_value = "all", env = "TEMPRO_ROLE")]
        roles: RoleSet,
    },
    /// Apply pending database migrations and exit.
    Migrate,
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;
    use tempro_api::Role;

    use super::*;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn serve_defaults_to_all_roles() {
        let cli = Cli::try_parse_from(["tempro", "serve"]).expect("valid args");
        assert!(matches!(cli.command, Command::Serve { roles } if roles == RoleSet::all()));
    }

    #[test]
    fn serve_accepts_combined_roles() {
        let cli =
            Cli::try_parse_from(["tempro", "serve", "--role", "api,realtime"]).expect("valid");
        let Command::Serve { roles } = cli.command else {
            panic!("expected serve");
        };
        assert_eq!(
            roles.iter().collect::<Vec<_>>(),
            vec![Role::Api, Role::Realtime]
        );
    }

    #[test]
    fn serve_rejects_unknown_roles() {
        assert!(Cli::try_parse_from(["tempro", "serve", "--role", "db"]).is_err());
    }

    #[test]
    fn migrate_and_global_config_flag_parse() {
        let cli =
            Cli::try_parse_from(["tempro", "migrate", "--config", "tempro.toml"]).expect("valid");
        assert!(matches!(cli.command, Command::Migrate));
        assert_eq!(cli.config, Some(PathBuf::from("tempro.toml")));
    }
}
