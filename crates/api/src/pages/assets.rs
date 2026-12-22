//! Scripts and styles, embedded in the binary.
//!
//! During a blue/green switch a page of one version may ask the other version
//! for its assets. The path is therefore fixed and the hash of the content is
//! only a query: any server answers with what it has, and only the content the
//! page asked for is cached.

use std::sync::LazyLock;

use axum::body::Bytes;
use axum::extract::{Path, RawQuery};
use axum::http::header;
use axum::response::{IntoResponse as _, Response};
use sha2::{Digest as _, Sha256};

use crate::error::ApiError;

const SCRIPT: &str = "text/javascript; charset=utf-8";

macro_rules! sources {
    ($($name:literal: $kind:expr),+ $(,)?) => {
        [$(($name, $kind, include_str!(concat!("../../assets/", $name)))),+]
    };
}

/// A module comes after those it imports: its content, and so its hash,
/// includes their versions.
const SOURCES: [(&str, &str, &str); 12] = sources![
    "icon.svg": "image/svg+xml",
    "page.css": "text/css; charset=utf-8",
    "dom.js": SCRIPT,
    "format.js": SCRIPT,
    "api.js": SCRIPT,
    "store.js": SCRIPT,
    "steps.js": SCRIPT,
    "verify.js": SCRIPT,
    "booked.js": SCRIPT,
    "picker.js": SCRIPT,
    "book.js": SCRIPT,
    "manage.js": SCRIPT,
];

struct Asset {
    name: &'static str,
    kind: &'static str,
    content: Bytes,
    version: String,
}

static ASSETS: LazyLock<Vec<Asset>> = LazyLock::new(|| {
    let mut assets: Vec<Asset> = Vec::new();
    for (name, kind, source) in SOURCES {
        let mut content = if kind == SCRIPT {
            without_comments(source)
        } else {
            source.to_owned()
        };
        for import in &assets {
            let (plain, versioned) = (
                format!("'./{}'", import.name),
                format!("'./{}?v={}'", import.name, import.version),
            );
            content = content.replace(&plain, &versioned);
        }
        let digest = Sha256::digest(content.as_bytes());
        let short = digest[..8]
            .iter()
            .fold(0, |n: u64, b| n << 8 | u64::from(*b));
        assets.push(Asset {
            name,
            kind,
            content: content.into(),
            version: format!("{short:016x}"),
        });
    }
    assets
});

/// Half of a script is comments and types for its authors: they stay here.
/// Only whole lines go, so nothing inside the code can be mistaken for one.
fn without_comments(source: &str) -> String {
    let mut code = String::with_capacity(source.len());
    let mut in_comment = false;
    for line in source.lines().map(str::trim) {
        in_comment |= line.starts_with("/*");
        if !in_comment && !line.is_empty() && !line.starts_with("//") {
            code.push_str(line);
            code.push('\n');
        }
        in_comment &= !line.ends_with("*/");
    }
    code
}

fn find(name: &str) -> Option<&'static Asset> {
    ASSETS.iter().find(|asset| asset.name == name)
}

/// The address of an asset, with its version.
pub(super) fn url(name: &str) -> String {
    let version = find(name).map_or("", |asset| &asset.version);
    format!("/assets/{name}?v={version}")
}

pub(super) async fn serve(Path(file): Path<String>, RawQuery(query): RawQuery) -> Response {
    let Some(asset) = find(&file) else {
        return ApiError::NOT_FOUND.into_response();
    };
    let asked = query.as_deref().and_then(|query| query.strip_prefix("v="));
    let caching = if asked == Some(&asset.version) {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    let headers = [
        (header::CONTENT_TYPE, asset.kind),
        (header::CACHE_CONTROL, caching),
    ];
    (headers, asset.content.clone()).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_lines_that_are_a_comment_are_removed() {
        let source = "// a\n/** b */\n/**\n * c\n */\n  let x = '/* d'; // e\n\n/* f\n*/\ny();\n";
        assert_eq!(without_comments(source), "let x = '/* d'; // e\ny();\n");
        for (name, kind, source) in SOURCES {
            // `/** @type {T} */ (x)` starting a line would hide what follows.
            let mut lines = source.lines().map(str::trim);
            let risky = |l: &str| kind == SCRIPT && l.starts_with("/*") && l.contains("*/");
            assert!(!lines.any(|l| risky(l) && !l.ends_with("*/")), "{name}");
        }
    }

    #[test]
    fn every_import_names_a_version() {
        for asset in ASSETS.iter().filter(|asset| asset.kind == SCRIPT) {
            let content = std::str::from_utf8(&asset.content).expect("UTF-8");
            // A module listed before its import would keep the plain name.
            assert!(!content.contains(".js'"), "{}", asset.name);
        }
    }
}
