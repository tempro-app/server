//! Selection of the database backend from a connection URL.

use std::str::FromStr;

/// Supported database backends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    /// Embedded SQLite file (`sqlite://...`).
    Sqlite,
    /// PostgreSQL server (`postgres://...` or `postgresql://...`).
    Postgres,
}

/// Errors raised when a database URL cannot be mapped to a [`Backend`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BackendError {
    /// The URL has no valid `scheme:` prefix (or what precedes the first
    /// `:` is a user name, as in `user:pass@host`). The input is never echoed
    /// because it may carry credentials.
    #[error("database URL has no scheme")]
    MissingScheme,
    /// The scheme is not one of the supported backends.
    #[error("unsupported database scheme `{0}` (expected sqlite or postgres)")]
    UnsupportedScheme(String),
}

impl FromStr for Backend {
    type Err = BackendError;

    fn from_str(url: &str) -> Result<Self, Self::Err> {
        let (scheme, rest) = url.split_once(':').ok_or(BackendError::MissingScheme)?;
        let scheme = scheme.to_ascii_lowercase();
        // Recognised schemes win: a sqlite path may legitimately contain `@`.
        match scheme.as_str() {
            "sqlite" => return Ok(Self::Sqlite),
            "postgres" | "postgresql" => return Ok(Self::Postgres),
            _ => {}
        }
        // Anything that is not a syntactically valid scheme (RFC 3986), or a
        // `user:pass@host` string where the "scheme" is really a user name
        // followed by a password, is reported without echoing the input.
        let valid_scheme = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
        if !valid_scheme || (!rest.starts_with("//") && rest.contains('@')) {
            return Err(BackendError::MissingScheme);
        }
        Err(BackendError::UnsupportedScheme(scheme))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_sqlite() {
        assert_eq!("sqlite:///data/tempro.db".parse(), Ok(Backend::Sqlite));
        assert_eq!("sqlite::memory:".parse(), Ok(Backend::Sqlite));
    }

    #[test]
    fn detects_sqlite_with_at_sign_in_path() {
        for url in [
            "sqlite:data/a@b.db",
            "sqlite://data/a@b.db",
            "sqlite:///abs/a@b.db",
            "SQLite:data/a@b.db?mode=rwc",
        ] {
            assert_eq!(url.parse(), Ok(Backend::Sqlite), "{url}");
        }
    }

    #[test]
    fn detects_postgres_with_credentials() {
        assert_eq!(
            "postgres://user:pass@db:5432/tempro".parse(),
            Ok(Backend::Postgres)
        );
        assert_eq!("postgresql:user@db".parse(), Ok(Backend::Postgres));
    }

    #[test]
    fn never_echoes_credentials_of_an_unknown_scheme() {
        let err = "mysql://user:pass@db/tempro"
            .parse::<Backend>()
            .expect_err("unsupported");
        assert_eq!(err, BackendError::UnsupportedScheme("mysql".into()));
        assert!(!err.to_string().contains("pass"), "{err}");

        let err = "user@host:5432/tempro"
            .parse::<Backend>()
            .expect_err("no scheme");
        assert_eq!(err, BackendError::MissingScheme);
        assert!(!err.to_string().contains("user"), "{err}");
    }

    #[test]
    fn detects_postgres_with_both_schemes() {
        assert_eq!("postgres://u@db/tempro".parse(), Ok(Backend::Postgres));
        assert_eq!("PostgreSQL://u@db/tempro".parse(), Ok(Backend::Postgres));
    }

    #[test]
    fn rejects_missing_scheme() {
        assert_eq!(
            "tempro.db".parse::<Backend>(),
            Err(BackendError::MissingScheme)
        );
    }

    #[test]
    fn never_echoes_credentials_of_a_url_without_scheme() {
        let err = "user:pass@host/tempro"
            .parse::<Backend>()
            .expect_err("no scheme");
        assert_eq!(err, BackendError::MissingScheme);
        assert!(!err.to_string().contains("user"), "{err}");
    }

    #[test]
    fn rejects_unknown_scheme() {
        let err = "mysql://db".parse::<Backend>().expect_err("unsupported");
        assert_eq!(err, BackendError::UnsupportedScheme("mysql".into()));
        assert_eq!(
            err.to_string(),
            "unsupported database scheme `mysql` (expected sqlite or postgres)"
        );
    }
}
