//! Runtime configuration: defaults, then an optional TOML file, then
//! `TEMPRO_*` environment variables (nested keys use `__`, e.g.
//! `TEMPRO_LOG__FORMAT=json`).

use std::fmt;
use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;

use figment::Figment;
use figment::providers::{Env, Format, Serialized, Toml};
use serde::{Deserialize, Serialize};

/// Full process configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Config {
    /// Address the HTTP server binds to.
    pub(crate) listen: SocketAddr,
    /// Database connection URL (`sqlite://...` or `postgres://...`).
    pub(crate) database_url: DatabaseUrl,
    /// Logging options.
    pub(crate) log: LogConfig,
    /// Graceful shutdown options.
    pub(crate) shutdown: ShutdownConfig,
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
            log: LogConfig {
                filter: "info".to_owned(),
                format: LogFormat::Pretty,
            },
            shutdown: ShutdownConfig {
                drain_delay_secs: 0,
                timeout_secs: 20,
            },
        }
    }
}

impl Config {
    /// Loads configuration from defaults, the optional file and the environment.
    ///
    /// # Errors
    /// Returns an error when a source cannot be parsed or a value is invalid.
    pub(crate) fn load(file: Option<&Path>) -> Result<Self, Box<figment::Error>> {
        // `DatabaseUrl` serializes redacted, so its real default is supplied
        // on its own, on top of the other defaults.
        let mut figment = Figment::from(Serialized::defaults(Self::default()))
            .merge(Serialized::default("database_url", DEFAULT_DATABASE_URL));
        if let Some(path) = file {
            figment = figment.merge(Toml::file_exact(path));
        }
        figment
            .merge(Env::prefixed("TEMPRO_").split("__"))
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

    #[test]
    fn defaults_apply_without_file_or_env() {
        Jail::expect_with(|jail| {
            jail.clear_env();
            assert_eq!(Config::load(None).expect("valid"), Config::default());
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
    fn shutdown_settings_come_from_the_environment() {
        Jail::expect_with(|jail| {
            jail.clear_env();
            jail.set_env("TEMPRO_SHUTDOWN__DRAIN_DELAY_SECS", "5");
            jail.set_env("TEMPRO_SHUTDOWN__TIMEOUT_SECS", "15");
            let shutdown = Config::load(None).expect("valid").shutdown;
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
            jail.clear_env();
            jail.create_file(
                "tempro.toml",
                r#"
                    listen = "127.0.0.1:9000"
                    database_url = "postgres://tempro@db/tempro"
                    [log]
                    format = "json"
                "#,
            )?;
            jail.set_env("TEMPRO_LISTEN", "127.0.0.1:9100");
            jail.set_env("TEMPRO_LOG__FILTER", "debug");

            let config = Config::load(Some(Path::new("tempro.toml"))).expect("valid");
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
            jail.clear_env();
            jail.set_env("TEMPRO_DATABASE_URL", SECRET_URL);

            // Over the default, and the real value (not the redacted form) is loaded.
            let config = Config::load(None).expect("valid");
            assert_eq!(config.database_url.expose(), SECRET_URL);

            // Over a file value as well.
            jail.create_file(
                "tempro.toml",
                r#"database_url = "sqlite://data/from-file.db?mode=rwc""#,
            )?;
            let config = Config::load(Some(Path::new("tempro.toml"))).expect("valid");
            assert_eq!(config.database_url.expose(), SECRET_URL);
            Ok(())
        });
    }

    #[test]
    fn missing_explicit_file_is_an_error() {
        Jail::expect_with(|jail| {
            jail.clear_env();
            assert!(Config::load(Some(Path::new("missing.toml"))).is_err());
            Ok(())
        });
    }

    #[test]
    fn invalid_values_are_rejected() {
        Jail::expect_with(|jail| {
            jail.clear_env();
            jail.set_env("TEMPRO_LISTEN", "not-an-address");
            assert!(Config::load(None).is_err());
            Ok(())
        });
    }
}
