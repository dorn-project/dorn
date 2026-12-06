//! Read Guix's published package catalog without evaluating Scheme.

use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs::File,
    io::{BufRead, BufReader},
    path::Path,
};

use dorn_index::Backend;
use flate2::bufread::GzDecoder;
use serde::Deserialize;

use crate::{
    archive::has_supported_archive_ext,
    model::{
        Ecosystem, QuarantineEntry, RawCandidate, github_slug, normalize_homepage, parse_semver,
        validate_https_url,
    },
};

#[derive(Deserialize)]
struct Package {
    name: String,
    version: String,
    location: String,
    homepage: Option<String>,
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
    upstream_url: &str,
    upstream_revision: &str,
    candidates: &mut Vec<RawCandidate>,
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
        let pin = package.source.iter().find_map(archive_pin);
        let (category, reason) = match (pin, parse_semver(&package.version)) {
            (Some((source_url, sha256)), Some(version)) => {
                let homepage = package.homepage.as_deref().and_then(normalize_homepage);
                let repo_url = github_slug(&source_url)
                    .or_else(|| homepage.as_deref().and_then(github_slug))
                    .map(|slug| format!("https://github.com/{slug}"));
                // The published feed does not identify language, backend, or license.
                candidates.push(RawCandidate {
                    ecosystem: Ecosystem::Guix,
                    upstream_name: package.name,
                    upstream_url: upstream_url.into(),
                    upstream_ref: package.location,
                    upstream_revision: upstream_revision.into(),
                    version,
                    license: String::new(),
                    homepage,
                    repo_url,
                    repology_project: None,
                    language: None,
                    source_url,
                    source_fallback: None,
                    sha256: Some(sha256),
                    sha512: None,
                    sha1: None,
                    allow_unpinned: false,
                    backend: Backend::Recipe,
                    detect_backend: true,
                    options: BTreeMap::new(),
                    patches: Vec::new(),
                    dependencies: Vec::new(),
                    features: BTreeMap::new(),
                    faithfulness: 0,
                });
                continue;
            }
            (None, _) => (
                "missing_source",
                "Guix export has no supported HTTPS archive with a flat SHA-256 pin",
            ),
            (Some(_), None) => ("non_semver", "Guix version cannot be represented as SemVer"),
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

fn archive_pin(source: &Source) -> Option<(String, String)> {
    if source.kind.as_str() != Some("url")
        || source.output_hash_mode.as_deref() != Some("flat")
        || source.output_hash_algo.as_deref() != Some("sha256")
    {
        return None;
    }
    let url = source
        .urls
        .iter()
        .find_map(|url| validate_https_url(url).filter(|url| has_supported_archive_ext(url)))?;
    Some((url, sri_sha256_hex(source.integrity.as_deref()?)?))
}

fn sri_sha256_hex(sri: &str) -> Option<String> {
    const BASE64: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let digest = sri.strip_prefix("sha256-")?.strip_suffix('=')?;
    if digest.len() != 43 {
        return None;
    }
    let mut hex = String::with_capacity(64);
    let mut buffer = 0u16;
    let mut bits = 0;
    for ch in digest.bytes() {
        buffer = (buffer << 6) | BASE64.iter().position(|&b| b == ch)? as u16;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            write!(hex, "{:02x}", (buffer >> bits) as u8).ok()?;
        }
    }
    (buffer & 0b11 == 0).then_some(hex)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn published_flat_pin_leaves_build_metadata_unknown() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("packages.json"),
            include_str!("../tests/fixtures/a2-guix.json"),
        )
        .unwrap();
        let (mut candidates, mut quarantine) = (Vec::new(), Vec::new());
        scan_guix(root.path(), "", "", &mut candidates, &mut quarantine).unwrap();
        assert_eq!(candidates.len(), 1);
        let candidate = &candidates[0];
        assert_eq!(candidate.source_url, "https://example.org/tiny-1.0.tar.gz");
        assert_eq!(
            candidate.sha256.as_deref(),
            Some("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f")
        );
        assert_eq!(candidate.language, None);
        assert_eq!(candidate.backend, Backend::Recipe);
        assert!(candidate.license.is_empty());
        assert_eq!(quarantine.len(), 2);
        assert_eq!(quarantine[0].category, "missing_source");
        assert_eq!(quarantine[1].category, "missing_source");
        assert!(sri_sha256_hex("sha256-AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh9=").is_none());
    }
}
