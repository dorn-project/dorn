//! Read Guix's published package catalog without evaluating Scheme.

use std::{
    fs::File,
    io::{BufRead, BufReader},
    path::Path,
};

use flate2::bufread::GzDecoder;
use serde::Deserialize;

use crate::{
    archive::has_supported_archive_ext,
    model::{Ecosystem, QuarantineEntry, RawCandidate, validate_https_url},
};

#[derive(Deserialize)]
struct Package {
    name: String,
    version: String,
    location: String,
    #[serde(default)]
    source: Vec<Source>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Source {
    #[serde(rename = "type")]
    kind: serde_json::Value,
    #[serde(default)]
    urls: Vec<String>,
    integrity: Option<String>,
    output_hash_mode: Option<String>,
    output_hash_algo: Option<String>,
}

pub fn scan_guix(
    root: &Path,
    _upstream_url: &str,
    _upstream_revision: &str,
    _candidates: &mut Vec<RawCandidate>,
    quarantine: &mut Vec<QuarantineEntry>,
) -> Result<(), String> {
    let plain = root.join("packages.json");
    let gzip = root.join("packages.json.gz");
    let (path, compressed) = if plain.is_file() {
        (plain, false)
    } else {
        (gzip, true)
    };
    let file = File::open(&path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut file = BufReader::new(file);
    let gzip_header = file
        .fill_buf()
        .map_err(|e| format!("read {}: {e}", path.display()))?
        .starts_with(&[0x1f, 0x8b]);
    let packages: Vec<Package> = if compressed || gzip_header {
        serde_json::from_reader(GzDecoder::new(file))
    } else {
        serde_json::from_reader(file)
    }
    .map_err(|e| format!("parse {}: {e}", path.display()))?;

    for package in packages {
        let (category, reason) = if package.source.iter().any(has_archive_pin) {
            (
                "missing_build_metadata",
                "Guix export does not identify the license, C/C++ language or build backend",
            )
        } else {
            (
                "missing_source",
                "Guix export has no supported HTTPS archive with a flat SHA-256 pin",
            )
        };
        quarantine.push(QuarantineEntry {
            ecosystem: Ecosystem::Guix,
            upstream_name: package.name,
            version: Some(package.version),
            upstream_ref: package.location,
            category: category.into(),
            reason: reason.into(),
        });
    }
    Ok(())
}

fn has_archive_pin(source: &Source) -> bool {
    source.kind.as_str() == Some("url")
        && source.output_hash_mode.as_deref() == Some("flat")
        && source.output_hash_algo.as_deref() == Some("sha256")
        && source.integrity.as_deref().is_some_and(|sri| {
            let Some(digest) = sri
                .strip_prefix("sha256-")
                .and_then(|s| s.strip_suffix('='))
            else {
                return false;
            };
            // SHA-256 SRI is 43 base64 characters plus one pad byte, with zero pad bits.
            digest.len() == 43
                && digest
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"+/".contains(&b))
                && b"AEIMQUYcgkosw048".contains(&digest.as_bytes()[42])
        })
        && source
            .urls
            .iter()
            .any(|url| validate_https_url(url).is_some_and(|url| has_supported_archive_ext(&url)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn published_flat_pins_do_not_supply_build_metadata() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("packages.json"),
            include_str!("../tests/fixtures/a2-guix.json"),
        )
        .unwrap();
        let (mut candidates, mut quarantine) = (Vec::new(), Vec::new());
        scan_guix(root.path(), "", "", &mut candidates, &mut quarantine).unwrap();
        assert!(candidates.is_empty());
        assert_eq!(quarantine[0].category, "missing_build_metadata");
        assert_eq!(quarantine[1].category, "missing_source");
        assert_eq!(quarantine[2].category, "missing_source");
    }
}
