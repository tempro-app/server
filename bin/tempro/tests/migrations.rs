//! `tempro schema-version` and `tempro migrate --down-to`, run as the real
//! binary: deployment scripts depend on their output and exit status.

#![allow(clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use uuid::Uuid;

/// A directory of its own for one test, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("tempro-cli-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        Self(dir)
    }

    fn database(&self) -> PathBuf {
        self.0.join("tempro.db")
    }

    /// Runs the binary against the SQLite database of this directory.
    fn tempro(&self, args: &[&str]) -> Output {
        // Forward slashes keep Windows drive paths valid inside the URL.
        let path = self.database().to_string_lossy().replace('\\', "/");
        tempro(&self.0, &format!("sqlite://{path}?mode=rwc"), args)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs the binary with the most verbose logs and only the given database
/// from the `TEMPRO_*` environment.
fn tempro(dir: &Path, database_url: &str, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tempro"));
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("TEMPRO_") {
            command.env_remove(name);
        }
    }
    command
        .current_dir(dir)
        .env("TEMPRO_DATABASE_URL", database_url)
        .env("RUST_LOG", "trace")
        .args(args)
        .output()
        .expect("run tempro")
}

/// The highest version in the migration directory of `backend`.
fn latest(backend: &str) -> i64 {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../crates/storage/migrations")
        .join(backend);
    std::fs::read_dir(dir)
        .expect("migration directory")
        .map(|entry| {
            let name = entry.expect("entry").file_name();
            let name = name.to_string_lossy();
            let (version, _) = name.split_once('_').expect("version");
            version.parse::<i64>().expect("number")
        })
        .max()
        .expect("migrations")
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn schema_version_prints_only_the_number_without_opening_the_database() {
    let dir = TempDir::new();
    let sqlite = dir.tempro(&["schema-version"]);
    assert!(sqlite.status.success(), "{}", stderr(&sqlite));
    let expected = format!("{}\n", latest("sqlite"));
    assert_eq!(String::from_utf8_lossy(&sqlite.stdout), expected);
    assert!(!dir.database().exists(), "the database was opened");

    // Nothing listens on this port.
    let url = "postgres://nobody@127.0.0.1:1/none";
    let postgres = tempro(&dir.0, url, &["schema-version"]);
    assert!(postgres.status.success(), "{}", stderr(&postgres));
    let expected = format!("{}\n", latest("postgres"));
    assert_eq!(String::from_utf8_lossy(&postgres.stdout), expected);
}

#[test]
fn down_to_the_current_version_succeeds_without_changes() {
    let dir = TempDir::new();
    let latest = latest("sqlite").to_string();
    assert!(dir.tempro(&["migrate"]).status.success());
    let before = std::fs::read(dir.database()).expect("database");
    let output = dir.tempro(&["migrate", "--down-to", &latest]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(std::fs::read(dir.database()).expect("database"), before);
}

#[test]
fn invalid_targets_fail_without_touching_the_database() {
    let dir = TempDir::new();
    let unknown = (latest("sqlite") + 1).to_string();
    for target in ["0", "-1", &unknown, "latest"] {
        let output = dir.tempro(&["migrate", "--down-to", target]);
        assert!(!output.status.success(), "{target}");
        assert!(!stderr(&output).is_empty(), "{target}: no message");
        assert!(
            !dir.database().exists(),
            "{target}: the database was opened"
        );
    }
    let zero = dir.tempro(&["migrate", "--down-to", "0"]);
    assert!(
        stderr(&zero).contains("cannot revert to version 0"),
        "{}",
        stderr(&zero)
    );
}

#[test]
fn a_setting_that_stops_serve_leaves_the_database_alone() {
    // Migrating first would keep the previous binary from starting again.
    for (setting, name) in [
        (
            "turnstile.hostnames = 'https://book.example'",
            "TEMPRO_TURNSTILE__HOSTNAMES",
        ),
        ("public_url = 'book.example'", "TEMPRO_PUBLIC_URL"),
        ("trusted_proxies = 'caddy'", "TEMPRO_TRUSTED_PROXIES"),
        (
            "rate_limit.write_burst = 0",
            "TEMPRO_RATE_LIMIT__WRITE_BURST",
        ),
    ] {
        let dir = TempDir::new();
        std::fs::write(dir.0.join("tempro.toml"), setting).expect("configuration");
        let refused = dir.tempro(&["--config", "tempro.toml", "serve"]);
        let errors = String::from_utf8_lossy(&refused.stderr);
        assert!(!refused.status.success(), "{setting}");
        assert!(errors.contains(name), "{errors}");
        assert!(!dir.database().exists(), "{setting}");
    }
}
