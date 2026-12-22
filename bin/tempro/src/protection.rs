//! Builds the protection of the public booking API from the configuration.

use std::sync::Arc;

use anyhow::Context as _;
use tempro_api::{Protection, RateLimit, TrustedProxies};
use tempro_turnstile::{Hostnames, Turnstile};

use crate::config::Config;

/// Checks the settings and says what is protected, without any secret.
///
/// # Errors
/// Returns an error for a limit, a proxy or a hostname that cannot be used, or
/// when verification is on and the system has no root certificates.
pub(crate) fn build(config: &Config) -> anyhow::Result<Protection> {
    let limits = &config.rate_limit;
    let reads = RateLimit::new(limits.read_burst, limits.read_per_minute)
        .context("TEMPRO_RATE_LIMIT__READ_BURST or __READ_PER_MINUTE")?;
    let writes = RateLimit::new(limits.write_burst, limits.write_per_minute)
        .context("TEMPRO_RATE_LIMIT__WRITE_BURST or __WRITE_PER_MINUTE")?;
    let proxies =
        TrustedProxies::parse(config.trusted_proxies.iter()).context("TEMPRO_TRUSTED_PROXIES")?;
    if proxies.is_empty() {
        tracing::info!(
            "no trusted proxy: clients are limited by the address that connects \
             (behind a proxy set TEMPRO_TRUSTED_PROXIES, or all of them share one limit)"
        );
    }
    let protection = Protection::new(reads, writes, proxies);

    let turnstile = &config.turnstile;
    let hostnames =
        Hostnames::parse(turnstile.hostnames.iter()).context("TEMPRO_TURNSTILE__HOSTNAMES")?;
    let Some(secret) = turnstile.secret_key() else {
        tracing::info!("Turnstile is disabled: bookings are not verified");
        return Ok(protection);
    };
    tracing::info!(?hostnames, "Turnstile is enabled: bookings are verified");
    let verifier = Turnstile::new(secret.to_owned(), hostnames).context("setting up Turnstile")?;
    Ok(protection.with_verifier(Arc::new(verifier)))
}

#[cfg(test)]
mod tests {
    use figment::Figment;
    use figment::providers::{Format as _, Serialized, Toml};

    use super::*;

    fn built(settings: &str) -> Result<String, String> {
        let config: Config = Figment::from(Serialized::defaults(Config::default()))
            .merge(Toml::string(settings))
            .extract()
            .expect("configuration");
        build(&config)
            .map(|protection| format!("{protection:?}"))
            .map_err(|error| format!("{error:#}"))
    }

    #[test]
    fn verification_is_on_only_with_a_secret_key() {
        assert!(built("").expect("valid").contains("verifies: false"));
        let blank = built("turnstile.secret_key = ' '").expect("valid");
        assert!(blank.contains("verifies: false"), "{blank}");
        let on = built("turnstile.secret_key = 'S3CRET'").expect("valid");
        assert!(on.contains("verifies: true") && !on.contains("S3CRET"));
    }

    #[test]
    fn unusable_settings_stop_the_start_and_are_named() {
        for (settings, name) in [
            ("rate_limit.read_burst = 0", "READ_BURST"),
            ("rate_limit.read_per_minute = 0", "READ_PER_MINUTE"),
            ("rate_limit.write_burst = 0", "WRITE_BURST"),
            ("rate_limit.write_per_minute = 0", "WRITE_PER_MINUTE"),
            ("trusted_proxies = 'caddy'", "TRUSTED_PROXIES"),
            ("trusted_proxies = '0.0.0.0/0'", "TRUSTED_PROXIES"),
            // Also while verification is off.
            (
                "turnstile.hostnames = 'https://book.example'",
                "TEMPRO_TURNSTILE__HOSTNAMES",
            ),
        ] {
            let error = built(settings).expect_err(settings);
            assert!(error.contains(name), "{error}");
        }
    }
}
