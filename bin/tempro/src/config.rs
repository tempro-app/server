//! Runtime configuration: defaults, then an optional TOML file, then
//! `TEMPRO_*` environment variables (nested keys use `__`, e.g.
//! `TEMPRO_LOG__FORMAT=json`).

mod protection;
mod smtp;

use std::fmt;
use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;

use figment::Figment;
use figment::providers::{Env, Format, Serialized, Toml};
use serde::{Deserialize, Serialize};

pub(crate) use self::protection::{List, RateLimitConfig, TurnstileConfig};
pub(crate) use self::smtp::SmtpConfig;

/// Full process configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Config {
    /// Address the HTTP server binds to.
    pub(crate) listen: SocketAddr,
    /// Database connection URL (`sqlite://...` or `postgres://...`). On
    /// PostgreSQL it should be a member of the non-owner `tempro_app` role.
    pub(crate) database_url: DatabaseUrl,
    /// PostgreSQL only: URL of the schema owner used to apply migrations
    /// (the application role cannot). Defaults to `database_url`.
    pub(crate) migration_database_url: Option<DatabaseUrl>,
    /// Apply pending migrations when `serve` starts. Turn it off where a
    /// separate `tempro migrate` step runs first (Kubernetes Job).
    pub(crate) migrate_on_start: bool,
    /// Insert the demo business (idempotent) when `serve` starts. For local
    /// development and evaluation only.
    pub(crate) seed_demo: bool,
    /// The address visitors open the server at, such as
    /// `https://book.example`: the QR codes of the booking pages contain it.
    pub(crate) public_url: Option<String>,
    /// Logging options.
    pub(crate) log: LogConfig,
    /// Graceful shutdown options.
    pub(crate) shutdown: ShutdownConfig,
    /// Proxies whose `X-Forwarded-For` is believed: IP addresses and CIDR
    /// ranges. Empty: the client is whoever opens the connection.
    pub(crate) trusted_proxies: List,
    /// Limits of the public booking API and the panel per client address.
    pub(crate) rate_limit: RateLimitConfig,
    /// Verification of new bookings with Cloudflare Turnstile.
    pub(crate) turnstile: TurnstileConfig,
    /// The mail server for the emails to customers.
    pub(crate) smtp: SmtpConfig,
}

/// Default database: relative to the working directory (`./data/tempro.db`),
/// handy for `cargo run`. The Docker image uses the absolute
/// `sqlite:///data/tempro.db` (note the third slash).
const DEFAULT_DATABASE_URL: &str = "sqlite://data/tempro.db?mode=rwc";

/// Database connection URL. It may contain a password, so its `Debug` and
/// `Serialize` output only show the scheme.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(transparent)]
pub(crate) struct DatabaseUrl(String);

impl DatabaseUrl {
    /// The full URL, credentials included. Never log it.
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }

    /// `scheme://[redacted]`, or `[redacted]` when there is no scheme.
    fn redacted(&self) -> String {
        match self.0.split_once("://") {
            Some((scheme, _)) => format!("{scheme}://[redacted]"),
            None => "[redacted]".to_owned(),
        }
    }
}

impl Serialize for DatabaseUrl {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.redacted())
    }
}

impl From<&str> for DatabaseUrl {
    fn from(url: &str) -> Self {
        Self(url.to_owned())
    }
}

impl fmt::Debug for DatabaseUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DatabaseUrl({})", self.redacted())
    }
}

/// Graceful shutdown options.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ShutdownConfig {
    /// Seconds to keep serving after `/readyz` turns unavailable, so load
    /// balancers stop routing new requests before the listener closes
    /// (for example, a few seconds in Kubernetes).
    pub(crate) drain_delay_secs: u64,
    /// Upper bound, in seconds, for in-flight requests and open connections
    /// to finish once the listener closes; remaining ones are dropped.
    pub(crate) timeout_secs: u64,
}

impl ShutdownConfig {
    pub(crate) const fn drain_delay(&self) -> Duration {
        Duration::from_secs(self.drain_delay_secs)
    }

    pub(crate) const fn timeout(&self) -> Duration {
        Duration::from_secs(self.timeout_secs)
    }
}

/// Logging options.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LogConfig {
    /// `tracing` filter directive, e.g. `info,tempro=debug`.
    pub(crate) filter: String,
    /// Output format.
    pub(crate) format: LogFormat,
}

/// Log output format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum LogFormat {
    /// Human readable, for terminals.
    Pretty,
    /// One JSON object per line, for log collectors.
    Json,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            listen: SocketAddr::from(([0, 0, 0, 0], 8080)),
            database_url: DatabaseUrl::from(DEFAULT_DATABASE_URL),
            migration_database_url: None,
            migrate_on_start: true,
            seed_demo: false,
            public_url: None,
            log: LogConfig {
                filter: "info".to_owned(),
                format: LogFormat::Pretty,
            },
            shutdown: ShutdownConfig {
                drain_delay_secs: 0,
                timeout_secs: 20,
            },
            trusted_proxies: List::default(),
            rate_limit: RateLimitConfig::default(),
            turnstile: TurnstileConfig::default(),
            smtp: SmtpConfig::default(),
        }
    }
}

/// Prefix of the environment variables read by [`Config::load`].
const ENV_PREFIX: &str = "TEMPRO_";

/// Whether a blank variable for `key` is the same as none. Compose passes a
/// variable that is not set as an empty string: that must not hide a limit,
/// a proxy, a secret key or the public address of the file.
fn blank_means_unset(key: &str) -> bool {
    ["public_url", "trusted_proxies"].contains(&key)
        || key.starts_with("rate_limit__")
        || key.starts_with("turnstile__")
        || key.starts_with("smtp__")
}

impl Config {
    /// The public address, or `None` when it is blank. Not checked yet.
    pub(crate) fn public_url(&self) -> Option<&str> {
        let url = self.public_url.as_deref().map(str::trim);
        url.filter(|url| !url.is_empty())
    }

    /// Loads configuration from defaults, the optional file and the environment.
    ///
    /// # Errors
    /// Returns an error when a source cannot be parsed or a value is invalid.
    pub(crate) fn load(file: Option<&Path>) -> Result<Self, Box<figment::Error>> {
        Self::load_with_env_prefix(file, ENV_PREFIX)
    }

    /// [`Config::load`] reading the variables that start with `env_prefix`.
    ///
    /// Tests use their own prefix so that they are isolated from the
    /// `TEMPRO_*` variables of the developer or CI without clearing the
    /// environment of the whole test process.
    fn load_with_env_prefix(
        file: Option<&Path>,
        env_prefix: &str,
    ) -> Result<Self, Box<figment::Error>> {
        // `DatabaseUrl` serializes redacted, so its real default is supplied
        // on its own, on top of the other defaults.
        let mut figment = Figment::from(Serialized::defaults(Self::default()))
            .merge(Serialized::default("database_url", DEFAULT_DATABASE_URL));
        if let Some(path) = file {
            figment = figment.merge(Toml::file_exact(path));
        }
        let env = Env::prefixed(env_prefix);
        let blank: Vec<String> = env
            .iter()
            .filter(|(key, value)| blank_means_unset(key.as_str()) && value.trim().is_empty())
            .map(|(key, _)| key.into_string())
            .collect();
        let mut apart: Vec<&str> = blank.iter().map(String::as_str).collect();
        for (key, value) in env.iter() {
            if smtp::TEXTS.contains(&key.as_str()) && !value.trim().is_empty() {
                figment =
                    figment.merge(Serialized::default(&key.as_str().replace("__", "."), value));
            }
        }
        apart.extend(smtp::TEXTS);
        figment
            .merge(env.ignore(&apart).split("__"))
            .extract()
            .map_err(Box::new)
    }
}

#[cfg(test)]
// `figment::Jail` closures must return `figment::Error`, which is large by design.
#[allow(clippy::result_large_err)]
mod tests {
    use figment::Jail;

    use super::*;

    /// Environment prefix of these tests: nobody sets it outside them, so
    /// they ignore the `TEMPRO_*` variables of the developer or CI.
    const TEST_PREFIX: &str = "TEMPRO_CONFIG_TEST_";

    /// [`Config::load`] reading `TEST_PREFIX` variables.
    fn load(file: Option<&Path>) -> Result<Config, Box<figment::Error>> {
        Config::load_with_env_prefix(file, TEST_PREFIX)
    }

    /// `TEST_PREFIX` followed by `key`.
    fn var(key: &str) -> String {
        format!("{TEST_PREFIX}{key}")
    }

    #[test]
    fn defaults_apply_without_file_or_env() {
        Jail::expect_with(|_jail| {
            assert_eq!(load(None).expect("valid"), Config::default());
            Ok(())
        });
    }

    #[test]
    fn shutdown_defaults_are_bounded() {
        let shutdown = Config::default().shutdown;
        assert_eq!(shutdown.drain_delay(), Duration::ZERO);
        assert_eq!(shutdown.timeout(), Duration::from_secs(20));
    }

    #[test]
    fn production_reads_tempro_variables() {
        // Operators configure the server through `TEMPRO_*`: renaming the
        // prefix would silently ignore their deployments.
        assert_eq!(ENV_PREFIX, "TEMPRO_");
    }

    #[test]
    fn shutdown_settings_come_from_the_environment() {
        Jail::expect_with(|jail| {
            jail.set_env(var("SHUTDOWN__DRAIN_DELAY_SECS"), "5");
            jail.set_env(var("SHUTDOWN__TIMEOUT_SECS"), "15");
            let shutdown = load(None).expect("valid").shutdown;
            assert_eq!(shutdown.drain_delay(), Duration::from_secs(5));
            assert_eq!(shutdown.timeout(), Duration::from_secs(15));
            Ok(())
        });
    }

    #[test]
    fn debug_output_never_contains_the_database_password() {
        let config = Config {
            database_url: DatabaseUrl::from("postgres://tempro:s3cr3t-pass@db:5432/tempro"),
            ..Config::default()
        };
        let debug = format!("{config:?}");
        assert!(!debug.contains("s3cr3t-pass"), "{debug}");
        assert!(debug.contains("postgres://[redacted]"), "{debug}");
        assert_eq!(
            config.database_url.expose(),
            "postgres://tempro:s3cr3t-pass@db:5432/tempro"
        );
    }

    #[test]
    fn serialized_config_never_contains_the_database_password() {
        let config = Config {
            database_url: DatabaseUrl::from("postgres://tempro:s3cr3t-pass@db:5432/tempro"),
            ..Config::default()
        };
        let serialized: String = Figment::from(Serialized::defaults(&config))
            .extract_inner("database_url")
            .expect("database_url is serialized");
        assert!(!serialized.contains("s3cr3t-pass"), "{serialized}");
        assert_eq!(serialized, "postgres://[redacted]");
    }

    #[test]
    fn debug_output_redacts_urls_without_a_scheme() {
        assert_eq!(
            format!("{:?}", DatabaseUrl::from("user:pass@host")),
            "DatabaseUrl([redacted])"
        );
    }

    #[test]
    fn file_overrides_defaults_and_env_overrides_file() {
        Jail::expect_with(|jail| {
            jail.create_file(
                "tempro.toml",
                r#"
                    listen = "127.0.0.1:9000"
                    database_url = "postgres://tempro@db/tempro"
                    [log]
                    format = "json"
                "#,
            )?;
            jail.set_env(var("LISTEN"), "127.0.0.1:9100");
            jail.set_env(var("LOG__FILTER"), "debug");

            let config = load(Some(Path::new("tempro.toml"))).expect("valid");
            assert_eq!(config.listen, SocketAddr::from(([127, 0, 0, 1], 9100)));
            assert_eq!(config.database_url.expose(), "postgres://tempro@db/tempro");
            assert_eq!(config.log.format, LogFormat::Json);
            assert_eq!(config.log.filter, "debug");
            Ok(())
        });
    }

    #[test]
    fn database_url_from_the_environment_overrides_default_and_file() {
        const SECRET_URL: &str = "postgres://tempro:s3cr3t-pass@db:5432/tempro";
        Jail::expect_with(|jail| {
            jail.set_env(var("DATABASE_URL"), SECRET_URL);

            // Over the default, and the real value (not the redacted form) is loaded.
            let config = load(None).expect("valid");
            assert_eq!(config.database_url.expose(), SECRET_URL);

            // Over a file value as well.
            jail.create_file(
                "tempro.toml",
                r#"database_url = "sqlite://data/from-file.db?mode=rwc""#,
            )?;
            let config = load(Some(Path::new("tempro.toml"))).expect("valid");
            assert_eq!(config.database_url.expose(), SECRET_URL);
            Ok(())
        });
    }

    #[test]
    fn startup_defaults_migrate_without_demo_data() {
        let config = Config::default();
        assert!(config.migrate_on_start);
        assert!(!config.seed_demo);
        assert_eq!(config.migration_database_url, None);
    }

    #[test]
    fn startup_settings_come_from_the_environment() {
        const OWNER_URL: &str = "postgres://owner:s3cr3t-pass@db:5432/tempro";
        Jail::expect_with(|jail| {
            jail.set_env(var("MIGRATE_ON_START"), "false");
            jail.set_env(var("SEED_DEMO"), "true");
            jail.set_env(var("MIGRATION_DATABASE_URL"), OWNER_URL);
            let config = load(None).expect("valid");
            assert!(!config.migrate_on_start);
            assert!(config.seed_demo);
            let owner = config.migration_database_url.expect("set");
            assert_eq!(owner.expose(), OWNER_URL);
            assert!(!format!("{owner:?}").contains("s3cr3t-pass"));
            Ok(())
        });
    }

    #[test]
    fn the_public_address_comes_from_the_file_or_the_environment() {
        const FILE: &str = "https://file.example";
        Jail::expect_with(|jail| {
            assert_eq!(load(None).expect("valid").public_url(), None);
            jail.create_file("tempro.toml", &format!("public_url = '{FILE}'"))?;
            jail.create_file("blank.toml", "public_url = ' '")?;
            let file = Some(Path::new("tempro.toml"));
            assert_eq!(load(file).expect("valid").public_url(), Some(FILE));
            for blank in ["", "  "] {
                jail.set_env(var("PUBLIC_URL"), blank);
                assert_eq!(load(None).expect("valid").public_url(), None);
                assert_eq!(load(file).expect("valid").public_url(), Some(FILE));
                let blank_file = load(Some(Path::new("blank.toml"))).expect("valid");
                assert_eq!(blank_file.public_url(), None);
            }
            jail.set_env(var("PUBLIC_URL"), " http://localhost:8080 ");
            let config = load(file).expect("valid");
            assert_eq!(config.public_url(), Some("http://localhost:8080"));
            Ok(())
        });
    }

    #[test]
    fn missing_explicit_file_is_an_error() {
        Jail::expect_with(|_jail| {
            assert!(load(Some(Path::new("missing.toml"))).is_err());
            Ok(())
        });
    }

    #[test]
    fn invalid_values_are_rejected() {
        Jail::expect_with(|jail| {
            jail.set_env(var("LISTEN"), "not-an-address");
            assert!(load(None).is_err());
            Ok(())
        });
    }
}
