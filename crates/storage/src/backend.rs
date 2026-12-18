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
    /// The URL has no `scheme:` prefix (or what precedes the first `:` is a
    /// user name, as in `user:pass@host`).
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
        // `user:pass@host`: the "scheme" is really a user name, followed by
        // a password. Never echo it back in an error.
        if !rest.starts_with("//") && rest.contains('@') {
            return Err(BackendError::MissingScheme);
        }
        match scheme.to_ascii_lowercase().as_str() {
            "sqlite" => Ok(Self::Sqlite),
            "postgres" | "postgresql" => Ok(Self::Postgres),
            other => Err(BackendError::UnsupportedScheme(other.to_owned())),
        }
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
