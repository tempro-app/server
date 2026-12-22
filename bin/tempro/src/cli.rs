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
    Migrate {
        /// Revert instead: undo every applied migration newer than VERSION,
        /// newest first. LOSES the data written to what they added. A normal
        /// rollback does not need it. Fails, without touching the database,
        /// unless VERSION is a schema version of this binary (1 or higher).
        #[arg(long, value_name = "VERSION")]
        down_to: Option<i64>,
    },
    /// Print the schema version this binary migrates to (for the configured
    /// backend) and exit, without opening the database.
    SchemaVersion,
    /// Apply pending migrations, insert the demo business if missing and
    /// exit. For local development and evaluation only.
    SeedDemo,
}

#[cfg(test)]
// `figment::Jail` closures must return `figment::Error`, which is large by design.
#[allow(clippy::result_large_err)]
mod tests {
    use clap::{CommandFactory, FromArgMatches};
    use figment::Jail;
    use tempro_api::Role;

    use super::*;

    /// Parses like the real binary but ignores `TEMPRO_*` variables, so the
    /// tests do not depend on the environment of the developer or CI.
    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        let command = Cli::command()
            .mut_arg("config", |arg| arg.env(None))
            .mut_subcommand("serve", |serve| serve.mut_arg("roles", |arg| arg.env(None)));
        command
            .try_get_matches_from(args)
            .and_then(|matches| Cli::from_arg_matches(&matches))
    }

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn roles_and_config_can_come_from_the_environment() {
        // No `clear_env`: clap only reads these two variables, both set here.
        Jail::expect_with(|jail| {
            jail.set_env("TEMPRO_ROLE", "worker");
            jail.set_env("TEMPRO_CONFIG", "from-env.toml");
            let cli = Cli::try_parse_from(["tempro", "serve"]).expect("valid args");
            assert_eq!(cli.config, Some(PathBuf::from("from-env.toml")));
            let Command::Serve { roles } = cli.command else {
                panic!("expected serve");
            };
            assert_eq!(roles.iter().collect::<Vec<_>>(), vec![Role::Worker]);
            Ok(())
        });
    }

    #[test]
    fn serve_defaults_to_all_roles() {
        let cli = parse(&["tempro", "serve"]).expect("valid args");
        assert!(matches!(cli.command, Command::Serve { roles } if roles == RoleSet::all()));
    }

    #[test]
    fn serve_accepts_combined_roles() {
        let cli = parse(&["tempro", "serve", "--role", "api,realtime"]).expect("valid");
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
        assert!(parse(&["tempro", "serve", "--role", "db"]).is_err());
    }

    #[test]
    fn migrate_and_global_config_flag_parse() {
        let cli = parse(&["tempro", "migrate", "--config", "tempro.toml"]).expect("valid");
        assert!(matches!(cli.command, Command::Migrate { down_to: None }));
        assert_eq!(cli.config, Some(PathBuf::from("tempro.toml")));
    }

    #[test]
    fn migrate_down_to_takes_an_integer_version() {
        let cli = parse(&["tempro", "migrate", "--down-to", "1"]).expect("valid");
        assert!(matches!(cli.command, Command::Migrate { down_to: Some(1) }));
        for args in [&["--down-to"][..], &["--down-to", "one"], &["1"]] {
            let args = [&["tempro", "migrate"], args].concat();
            assert!(parse(&args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn schema_version_parses() {
        let cli = parse(&["tempro", "schema-version"]).expect("valid");
        assert!(matches!(cli.command, Command::SchemaVersion));
    }

    #[test]
    fn seed_demo_parses() {
        let cli = parse(&["tempro", "seed-demo"]).expect("valid");
        assert!(matches!(cli.command, Command::SeedDemo));
    }
}
