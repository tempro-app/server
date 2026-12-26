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
    /// The owner of a business in the panel.
    Owner {
        #[command(subcommand)]
        action: OwnerAction,
    },
}

#[derive(Debug, Subcommand)]
pub(crate) enum OwnerAction {
    /// Add the first owner of a business, who can then sign in to the panel
    /// with a code sent to that email. Fails, without changing anything, when
    /// the business already has an owner or the email is already a member.
    Add {
        /// The name of the business in its public address.
        #[arg(long, value_name = "SLUG")]
        business: String,
        /// Where the owner gets the codes.
        #[arg(long)]
        email: String,
    },
    /// Make somebody else the owner of a business, at once and without asking
    /// anybody: for an owner who lost access. An owner who can sign in offers
    /// the ownership from the panel instead. Any offer that is open there is
    /// dropped. Both get an email, which the worker of the server sends, if
    /// this command has the settings of the mail server (`TEMPRO_SMTP__*`).
    /// Fails, without changing anything, when the business has no owner or the
    /// email is that of the owner.
    Transfer {
        /// The name of the business in its public address.
        #[arg(long, value_name = "SLUG")]
        business: String,
        /// Where the new owner gets the codes. Somebody who is not a member
        /// yet becomes one.
        #[arg(long)]
        email: String,
        /// Remove the previous owner from the business. Without this they stay
        /// as an admin.
        #[arg(long)]
        remove_previous: bool,
    },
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

    #[test]
    fn owner_add_needs_a_business_and_an_email() {
        let add = ["tempro", "owner", "add"];
        let (business, email) = (["--business", "demo"], ["--email", "ana@mail.example"]);
        let cli = parse(&[&add[..], &business, &email].concat()).expect("valid");
        let Command::Owner {
            action:
                OwnerAction::Add {
                    business: b,
                    email: e,
                },
        } = cli.command
        else {
            panic!("expected owner add");
        };
        assert_eq!((&*b, &*e), ("demo", "ana@mail.example"));
        for args in [&business[..], &email, &[]] {
            assert!(parse(&[&add[..], args].concat()).is_err(), "{args:?}");
        }
        assert!(parse(&["tempro", "owner"]).is_err());
    }

    #[test]
    fn owner_transfer_keeps_the_previous_owner_unless_told() {
        let transfer = ["tempro", "owner", "transfer"];
        let (business, email) = (["--business", "demo"], ["--email", "ana@mail.example"]);
        for (more, removes) in [(&[][..], false), (&["--remove-previous"], true)] {
            let args = [&transfer[..], &business, &email, more].concat();
            let cli = parse(&args).expect("valid");
            let Command::Owner {
                action:
                    OwnerAction::Transfer {
                        business,
                        email,
                        remove_previous,
                    },
            } = cli.command
            else {
                panic!("expected owner transfer");
            };
            assert_eq!((&*business, &*email), ("demo", "ana@mail.example"));
            assert_eq!(remove_previous, removes);
        }
        for args in [&business[..], &email, &[]] {
            let args = [&transfer[..], args].concat();
            assert!(parse(&args).is_err(), "{args:?}");
        }
    }
}
