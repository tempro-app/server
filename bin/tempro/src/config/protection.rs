//! Settings that protect the public booking API and the panel against abuse.

use std::fmt;

use serde::de::{Deserializer, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};

/// Requests one client address may make under `/v1/businesses/`, `/b/` and
/// `/v1/panel/` together. Bookings, cancellations, changes and signing in are
/// writes. Several customers share an address
/// (the Wi-Fi of the shop, the CGNAT of a mobile operator), so the defaults
/// for writes are not lower.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RateLimitConfig {
    /// Reads at once.
    pub(crate) read_burst: u32,
    /// Reads regained per minute.
    pub(crate) read_per_minute: u32,
    /// Writes at once.
    pub(crate) write_burst: u32,
    /// Writes regained per minute.
    pub(crate) write_per_minute: u32,
}

impl Default for RateLimitConfig {
    fn default() -> Self {
        Self {
            read_burst: 60,
            read_per_minute: 120,
            write_burst: 10,
            write_per_minute: 10,
        }
    }
}

/// Cloudflare Turnstile.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct TurnstileConfig {
    /// The secret key of the widget. Without it nothing is verified.
    #[serde(default)]
    secret_key: SecretKey,
    /// The public site key of the same widget, for the booking pages.
    #[serde(default)]
    site_key: String,
    /// The sites whose tokens are accepted. Empty: any the widget allows.
    #[serde(default)]
    pub(crate) hostnames: List,
}

impl TurnstileConfig {
    /// The secret key, or `None` when it is blank: Compose passes a variable
    /// that is not set as an empty string. Never log it.
    pub(crate) fn secret_key(&self) -> Option<&str> {
        Some(self.secret_key.0.trim()).filter(|key| !key.is_empty())
    }

    /// The site key, or `None` when it is blank.
    pub(crate) fn site_key(&self) -> Option<&str> {
        Some(self.site_key.trim()).filter(|key| !key.is_empty())
    }
}

/// A secret: neither `Debug` nor `Serialize` show it, nor does the error when
/// it is not a text.
#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct SecretKey(String);

impl SecretKey {
    /// The secret itself. Never log it.
    pub(super) fn expose(&self) -> &str {
        &self.0
    }

    const fn shown(&self) -> &'static str {
        if self.0.is_empty() { "" } else { "[redacted]" }
    }
}

impl<'de> Deserialize<'de> for SecretKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Text;

        impl Text {
            fn refused<E: serde::de::Error>() -> Result<SecretKey, E> {
                Err(E::custom("a secret must be a text: write it in quotes"))
            }
        }

        // The methods for other values repeat the value unless replaced.
        impl Visitor<'_> for Text {
            type Value = SecretKey;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a text")
            }

            fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<SecretKey, E> {
                Ok(SecretKey(text.to_owned()))
            }

            fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<SecretKey, E> {
                Self::refused()
            }

            fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<SecretKey, E> {
                Self::refused()
            }

            fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<SecretKey, E> {
                Self::refused()
            }

            fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<SecretKey, E> {
                Self::refused()
            }
        }

        deserializer.deserialize_any(Text)
    }
}

impl Serialize for SecretKey {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.shown())
    }
}

impl fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SecretKey({})", self.shown())
    }
}

/// Texts: a list in a file, separated by commas in a variable.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub(crate) struct List(Vec<String>);

impl List {
    pub(crate) fn iter(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(String::as_str)
    }

    fn extend(&mut self, text: &str) {
        let items = text.split(',').map(str::trim).filter(|i| !i.is_empty());
        self.0.extend(items.map(str::to_owned));
    }
}

impl<'de> Deserialize<'de> for List {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Items;

        impl<'de> Visitor<'de> for Items {
            type Value = List;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a list of texts, or one text separated by commas")
            }

            fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<List, E> {
                let mut list = List::default();
                list.extend(text);
                Ok(list)
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<List, A::Error> {
                let mut list = List::default();
                while let Some(item) = items.next_element::<String>()? {
                    list.extend(&item);
                }
                Ok(list)
            }
        }

        deserializer.deserialize_any(Items)
    }
}

#[cfg(test)]
// `figment::Jail` closures must return `figment::Error`, which is large by design.
#[allow(clippy::result_large_err)]
mod tests {
    use std::path::Path;

    use figment::Jail;

    use crate::config::Config;

    const PREFIX: &str = "TEMPRO_PROTECTION_TEST_";
    const SECRET: &str = "0x4AAAA-the_secret";

    /// The configuration with these variables and this file.
    fn load(vars: &[(&str, &str)], file: &str) -> Result<Config, Box<figment::Error>> {
        let mut loaded = None;
        Jail::expect_with(|jail| {
            jail.create_file("tempro.toml", file)?;
            for (key, value) in vars {
                jail.set_env(format!("{PREFIX}{key}"), value);
            }
            let path = Path::new("tempro.toml");
            loaded = Some(Config::load_with_env_prefix(Some(path), PREFIX));
            Ok(())
        });
        loaded.expect("loaded")
    }

    #[test]
    fn by_default_clients_are_limited_and_nobody_is_trusted_or_verified() {
        let config = load(&[], "").expect("valid");
        assert_eq!(config, Config::default());
        assert_eq!(config.trusted_proxies.iter().count(), 0);
        let limits = config.rate_limit;
        assert_eq!((limits.read_burst, limits.read_per_minute), (60, 120));
        assert_eq!((limits.write_burst, limits.write_per_minute), (10, 10));
        assert_eq!(config.turnstile.secret_key(), None);
        assert_eq!(config.turnstile.site_key(), None);
        assert_eq!(config.turnstile.hostnames.iter().count(), 0);
    }

    #[test]
    fn everything_comes_from_the_environment() {
        let config = load(
            &[
                ("TRUSTED_PROXIES", "10.0.0.2, 172.18.0.0/16,::1"),
                ("RATE_LIMIT__READ_BURST", "1"),
                ("RATE_LIMIT__READ_PER_MINUTE", "2"),
                ("RATE_LIMIT__WRITE_BURST", "3"),
                ("RATE_LIMIT__WRITE_PER_MINUTE", "4"),
                ("TURNSTILE__SECRET_KEY", SECRET),
                ("TURNSTILE__SITE_KEY", " 0x4BBBB-the_site "),
                ("TURNSTILE__HOSTNAMES", "book.example"),
            ],
            "",
        )
        .expect("valid");
        let proxies: Vec<_> = config.trusted_proxies.iter().collect();
        assert_eq!(proxies, ["10.0.0.2", "172.18.0.0/16", "::1"]);
        let limits = config.rate_limit;
        assert_eq!((limits.read_burst, limits.read_per_minute), (1, 2));
        assert_eq!((limits.write_burst, limits.write_per_minute), (3, 4));
        assert_eq!(config.turnstile.secret_key(), Some(SECRET));
        assert_eq!(config.turnstile.site_key(), Some("0x4BBBB-the_site"));
        let hostnames: Vec<_> = config.turnstile.hostnames.iter().collect();
        assert_eq!(hostnames, ["book.example"]);
    }

    #[test]
    fn a_file_may_use_lists_and_leave_things_out() {
        let file = r#"
            trusted_proxies = ["10.0.0.2", "10.0.0.3"]
            [rate_limit]
            write_burst = 5
            [turnstile]
            hostnames = ["a.example", "b.example"]
        "#;
        let config = load(&[], file).expect("valid");
        assert_eq!(config.trusted_proxies.iter().count(), 2);
        assert_eq!(config.rate_limit.write_burst, 5);
        assert_eq!(config.rate_limit.read_burst, 60);
        assert_eq!(config.turnstile.hostnames.iter().count(), 2);
    }

    #[test]
    fn blank_variables_are_the_same_as_none() {
        for blank in ["", "  "] {
            let vars = [
                ("TRUSTED_PROXIES", blank),
                ("TURNSTILE__SECRET_KEY", blank),
                ("TURNSTILE__SITE_KEY", blank),
                ("TURNSTILE__HOSTNAMES", blank),
            ];
            let config = load(&vars, "").expect("valid");
            assert_eq!(config.trusted_proxies.iter().count(), 0);
            assert_eq!(config.turnstile.secret_key(), None);
            assert_eq!(config.turnstile.site_key(), None);
            assert_eq!(config.turnstile.hostnames.iter().count(), 0);
        }
    }

    #[test]
    fn a_blank_limit_does_not_replace_the_file_or_the_default() {
        for blank in ["", "  "] {
            let vars = [
                ("RATE_LIMIT__READ_BURST", blank),
                ("RATE_LIMIT__READ_PER_MINUTE", blank),
                ("RATE_LIMIT__WRITE_BURST", blank),
                ("RATE_LIMIT__WRITE_PER_MINUTE", "7"),
            ];
            let config = load(&vars, "[rate_limit]\nwrite_burst = 5").expect("valid");
            let limits = config.rate_limit;
            assert_eq!((limits.read_burst, limits.read_per_minute), (60, 120));
            assert_eq!((limits.write_burst, limits.write_per_minute), (5, 7));
        }
    }

    #[test]
    fn a_blank_variable_does_not_turn_off_what_the_file_sets() {
        let file = format!(
            "trusted_proxies = '10.0.0.2'\n\
             [turnstile]\nsecret_key = '{SECRET}'\nhostnames = 'book.example'"
        );
        for blank in ["", "  "] {
            let vars = [
                ("TRUSTED_PROXIES", blank),
                ("TURNSTILE__SECRET_KEY", blank),
                ("TURNSTILE__HOSTNAMES", blank),
            ];
            let config = load(&vars, &file).expect("valid");
            assert_eq!(config, load(&[], &file).expect("valid"));
            assert_eq!(config.turnstile.secret_key(), Some(SECRET));
        }
    }

    #[test]
    fn the_secret_key_is_never_shown() {
        let config = load(&[("TURNSTILE__SECRET_KEY", SECRET)], "").expect("valid");
        let debug = format!("{config:?}");
        assert!(!debug.contains(SECRET), "{debug}");
        assert!(debug.contains("SecretKey([redacted])"), "{debug}");
        let json = serde_json::to_string(&config).expect("JSON");
        assert!(!json.contains(SECRET), "{json}");
    }

    #[test]
    fn limits_are_numbers() {
        for wrong in ["-1", "many", "1 0"] {
            assert!(load(&[("RATE_LIMIT__WRITE_BURST", wrong)], "").is_err());
        }
    }
}
