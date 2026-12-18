//! Runtime configuration: defaults, then an optional TOML file, then
//! `TEMPRO_*` environment variables (nested keys use `__`, e.g.
//! `TEMPRO_LOG__FORMAT=json`).

use std::net::SocketAddr;
use std::path::Path;

use figment::Figment;
use figment::providers::{Env, Format, Serialized, Toml};
use serde::{Deserialize, Serialize};

/// Full process configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Config {
    /// Address the HTTP server binds to.
    pub(crate) listen: SocketAddr,
    /// Database connection URL (`sqlite://...` or `postgres://...`).
    pub(crate) database_url: String,
    /// Logging options.
    pub(crate) log: LogConfig,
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
            database_url: "sqlite://data/tempro.db?mode=rwc".to_owned(),
            log: LogConfig {
                filter: "info".to_owned(),
                format: LogFormat::Pretty,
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
        let mut figment = Figment::from(Serialized::defaults(Self::default()));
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
        Jail::expect_with(|_| {
            assert_eq!(Config::load(None).expect("valid"), Config::default());
            Ok(())
        });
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
            jail.set_env("TEMPRO_LISTEN", "127.0.0.1:9100");
            jail.set_env("TEMPRO_LOG__FILTER", "debug");

            let config = Config::load(Some(Path::new("tempro.toml"))).expect("valid");
            assert_eq!(config.listen, SocketAddr::from(([127, 0, 0, 1], 9100)));
            assert_eq!(config.database_url, "postgres://tempro@db/tempro");
            assert_eq!(config.log.format, LogFormat::Json);
            assert_eq!(config.log.filter, "debug");
            Ok(())
        });
    }

    #[test]
    fn missing_explicit_file_is_an_error() {
        Jail::expect_with(|_| {
            assert!(Config::load(Some(Path::new("missing.toml"))).is_err());
            Ok(())
        });
    }

    #[test]
    fn invalid_values_are_rejected() {
        Jail::expect_with(|jail| {
            jail.set_env("TEMPRO_LISTEN", "not-an-address");
            assert!(Config::load(None).is_err());
            Ok(())
        });
    }
}
