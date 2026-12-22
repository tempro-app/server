//! Reversible migrations on both backends: every version ships an up and a
//! down, the downs restore the previous schema exactly, and an unsafe revert
//! is refused before anything changes.
//!
//! The tests read the migration directories, so a new migration is covered
//! without touching them. PostgreSQL ones are skipped without
//! `TEMPRO_TEST_POSTGRES_URL` (see `support`).

#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::type_complexity,
    clippy::unwrap_used
)]

#[path = "../support/mod.rs"]
mod support;

mod files;
mod postgres;
mod refusals;
mod round_trip;
mod snapshot;
mod sqlite;

use std::path::{Path, PathBuf};

use sqlx::migrate::Migrator;

/// The migration directory of a backend (`postgres` or `sqlite`).
fn directory(backend: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("migrations")
        .join(backend)
}

/// The migrations of a backend, read from disk. Going below version 1 needs
/// it: the public API refuses to, because that drops every table.
async fn migrator(backend: &str) -> Migrator {
    Migrator::new(directory(backend)).await.expect("migrations")
}

/// The versions of `migrator`, oldest first, once each.
fn versions(migrator: &Migrator) -> Vec<i64> {
    let mut versions: Vec<i64> = migrator.iter().map(|m| m.version).collect();
    versions.dedup();
    versions
}

fn latest(migrator: &Migrator) -> i64 {
    *versions(migrator).last().expect("at least one migration")
}

/// Rows of `_sqlx_migrations` written by binaries that shipped the first
/// migrations as plain `NNNN_name.sql` files: version, description and
/// SHA-384 of the up script. Deployed databases hold them, so they are frozen.
const PUBLISHED_POSTGRES: [(i64, &str, &str); 2] = [
    (
        1,
        "schema",
        "5e7f5cc9c5198e80fbbcfdd32eccf11325fbae508bbe59d3bead78f7d4c236395ee485629c847e2fe8ea781ba169fc78",
    ),
    (
        2,
        "tenant isolation",
        "af8ef8c667ad93cac6ba1f1a34c85391d7ff859e7a61514acadfcd7efee8945e048bc8ad91e166b79352968c0a8c299c",
    ),
];

/// Like [`PUBLISHED_POSTGRES`], for SQLite.
const PUBLISHED_SQLITE: [(i64, &str, &str); 1] = [(
    1,
    "schema",
    "976d086979bed478a3304dce4cebf76f8623b62e45b46c0e075dd139eb58f5d1e1f125dc665353b34ebaed2b6e7bbdc4",
)];

/// The renamed up files must still match what deployed databases recorded.
#[tokio::test]
async fn published_migrations_keep_their_description_and_checksum() {
    for (backend, published) in [
        ("postgres", &PUBLISHED_POSTGRES[..]),
        ("sqlite", &PUBLISHED_SQLITE[..]),
    ] {
        let migrator = migrator(backend).await;
        for (version, description, checksum) in published {
            let up = migrator
                .iter()
                .find(|m| m.version == *version && m.migration_type.is_up_migration())
                .expect("published version");
            assert_eq!(up.description, *description, "{backend} {version}");
            assert_eq!(hex(&up.checksum), *checksum, "{backend} {version}");
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}
