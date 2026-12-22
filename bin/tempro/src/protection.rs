//! Builds the protection of the public booking API from the configuration.

use std::sync::Arc;

use anyhow::Context as _;
use tempro_api::{Protection, RateLimit, SiteKey, TrustedProxies};
use tempro_turnstile::{Hostnames, Turnstile};

use crate::config::Config;

/// Checks the settings and says what is protected, without any secret.
///
/// # Errors
/// Returns an error for a limit, a proxy, a hostname or a site key that cannot
/// be used, for one Turnstile key without the other, or when verification is on
/// and the system has no root certificates.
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
    let (secret, site_key) = match (turnstile.secret_key(), turnstile.site_key()) {
        (Some(secret), Some(site_key)) => (secret, site_key),
        (None, None) => {
            tracing::info!("Turnstile is disabled: bookings are not verified");
            return Ok(protection);
        }
        (Some(_), None) => anyhow::bail!(
            "TEMPRO_TURNSTILE__SECRET_KEY is set but TEMPRO_TURNSTILE__SITE_KEY is not: the \
             booking page could not show the widget and nobody could book. Set both or neither"
        ),
        (None, Some(_)) => anyhow::bail!(
            "TEMPRO_TURNSTILE__SITE_KEY is set but TEMPRO_TURNSTILE__SECRET_KEY is not: bookings \
             would not be verified. Set both or neither"
        ),
    };
    // It would be published in every page.
    anyhow::ensure!(
        secret != site_key,
        "TEMPRO_TURNSTILE__SITE_KEY is the secret key: use the site key of the widget"
    );
    let site_key = SiteKey::parse(site_key).context("TEMPRO_TURNSTILE__SITE_KEY")?;
    tracing::info!(?hostnames, "Turnstile is enabled: bookings are verified");
    let verifier = Turnstile::new(secret.to_owned(), hostnames).context("setting up Turnstile")?;
    Ok(protection.with_verifier(Arc::new(verifier), site_key))
}

#[cfg(test)]
mod tests {
    use figment::Figment;
    use figment::providers::{Format as _, Serialized, Toml};

    use super::*;

    const SITE_KEY: &str = "1x00000000000000000000AA";

    fn keys(secret: &str, site: &str) -> String {
        format!("[turnstile]\nsecret_key = '{secret}'\nsite_key = '{site}'")
    }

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
    fn verification_is_on_only_with_both_keys() {
        assert!(built("").expect("valid").contains("verifies: false"));
        let blank = built(&keys(" ", "")).expect("valid");
        assert!(blank.contains("verifies: false"), "{blank}");
        let on = built(&keys("S3CRET", SITE_KEY)).expect("valid");
        assert!(on.contains("verifies: true") && !on.contains("S3CRET"));
    }

    #[test]
    fn one_key_without_the_other_stops_the_start() {
        for (secret, site) in [("S3CRET", ""), ("S3CRET", " "), ("", SITE_KEY)] {
            let error = built(&keys(secret, site)).expect_err("one key");
            assert!(error.contains("both or neither"), "{error}");
            assert!(error.contains("TEMPRO_TURNSTILE__SITE_KEY"), "{error}");
            assert!(error.contains("TEMPRO_TURNSTILE__SECRET_KEY"), "{error}");
            assert!(!error.contains("S3CRET"), "{error}");
        }
        for site in ["short", "0x4AAAA<script>", "the-same-secret"] {
            let error = built(&keys("the-same-secret", site)).expect_err(site);
            assert!(error.contains("TEMPRO_TURNSTILE__SITE_KEY"), "{error}");
            assert!(!error.contains("the-same-secret"), "{error}");
        }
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
