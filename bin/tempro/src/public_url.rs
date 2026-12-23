//! The public address of the server, from the configuration.

use anyhow::Context as _;
use tempro_api::PublicUrl;

use crate::config::Config;

/// Checks the address, if there is one.
///
/// # Errors
/// Returns an error for an address that cannot be used: a printed QR code
/// cannot be corrected later.
pub(crate) fn build(config: &Config) -> anyhow::Result<Option<PublicUrl>> {
    let url = config.public_url().map(PublicUrl::parse).transpose();
    let url = url.context("TEMPRO_PUBLIC_URL")?;
    if url.is_none() {
        tracing::info!("TEMPRO_PUBLIC_URL is not set: there are no QR codes of the booking pages");
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use figment::Figment;
    use figment::providers::{Format as _, Serialized, Toml};

    use super::*;

    fn built(url: &str) -> anyhow::Result<Option<PublicUrl>> {
        let config: Config = Figment::from(Serialized::defaults(Config::default()))
            .merge(Toml::string(&format!("public_url = '{url}'")))
            .extract()
            .expect("configuration");
        build(&config)
    }

    #[test]
    fn the_address_is_optional() {
        assert_eq!(build(&Config::default()).expect("valid"), None);
        for blank in ["", "  "] {
            assert_eq!(built(blank).expect("valid"), None);
        }
        let url = PublicUrl::parse("https://book.example").expect("address");
        for set in ["https://book.example", " https://book.example/ "] {
            assert_eq!(built(set).expect("valid").as_ref(), Some(&url));
        }
    }

    #[test]
    fn an_unusable_address_is_an_error_that_names_the_variable() {
        for wrong in ["book.example", "https://ana:S3CRET@book.example"] {
            let error = format!("{:#}", built(wrong).expect_err(wrong));
            assert!(error.contains("TEMPRO_PUBLIC_URL"), "{error}");
            assert!(error.contains("https://book.example,"), "{error}");
            assert!(!error.contains("S3CRET"), "{error}");
        }
    }
}
