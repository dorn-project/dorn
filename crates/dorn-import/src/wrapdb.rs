//! Static Meson WrapDB (`subprojects/<name>.wrap` + `releases.json`) importer.

use std::{collections::BTreeMap, fs, path::Path};

use dorn_index::Backend;
use serde::Deserialize;

use crate::{
    archive::has_supported_archive_ext,
    model::{Ecosystem, QuarantineEntry, RawCandidate, is_hex, parse_semver, validate_https_url},
    spdx_norm::normalize_license,
};

#[derive(Deserialize)]
struct WrapRelease {
    #[serde(default)]
    versions: Vec<String>,
    #[serde(default)]
    dependency_names: Vec<String>,
}

/// Scan a `mesonbuild/wrapdb` checkout (`<root>/subprojects/<name>.wrap` + `<root>/releases.json`).
/// WrapDB wraps do not always embed a license field in `.wrap`, so an optional license map
/// (e.g. from curated config or cross-ecosystem matching) can supply verified SPDX expressions;
/// wraps without a verified SPDX license are quarantined.
pub fn scan_wrapdb(
    root: &Path,
    upstream_url: &str,
    upstream_revision: &str,
    known_licenses: &BTreeMap<String, String>,
    candidates: &mut Vec<RawCandidate>,
    quarantine: &mut Vec<QuarantineEntry>,
) -> Result<(), String> {
    let subprojects = root.join("subprojects");
    if !subprojects.is_dir() {
        return Err(format!(
            "missing subprojects/ directory in {}",
            root.display()
        ));
    }
    let releases: BTreeMap<String, WrapRelease> = root
        .join("releases.json")
        .is_file()
        .then(|| {
            fs::read_to_string(root.join("releases.json"))
                .ok()
                .and_then(|t| serde_json::from_str(&t).ok())
        })
        .flatten()
        .unwrap_or_default();

    let mut wraps: Vec<_> = fs::read_dir(&subprojects)
        .map_err(|e| format!("read {}: {e}", subprojects.display()))?
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|ext| ext == "wrap"))
        .collect();
    wraps.sort_by_key(|e| e.file_name());

    for entry in wraps {
        let path = entry.path();
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let rel_ref = format!("subprojects/{stem}.wrap");
        let text = match fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                quarantine.push(QuarantineEntry {
                    ecosystem: Ecosystem::Wrapdb,
                    upstream_name: stem.to_owned(),
                    version: None,
                    upstream_ref: rel_ref,
                    category: "parse_error".into(),
                    reason: format!("read .wrap: {e}"),
                });
                continue;
            }
        };
        let props = parse_wrap_ini(&text);

        // Reject wraps that overlay a separate patch_directory (requires Meson wrap patch archive).
        if props.contains_key("patch_directory")
            || props.contains_key("patch_url")
            || props.contains_key("diff_files")
        {
            quarantine.push(QuarantineEntry {
                ecosystem: Ecosystem::Wrapdb,
                upstream_name: stem.to_owned(),
                version: None,
                upstream_ref: rel_ref,
                category: "unsupported_patch".into(),
                reason: "WrapDB wrap requires Meson patch_directory/patch_url overlay".into(),
            });
            continue;
        }

        let Some(raw_url) = props.get("source_url") else {
            quarantine.push(QuarantineEntry {
                ecosystem: Ecosystem::Wrapdb,
                upstream_name: stem.to_owned(),
                version: None,
                upstream_ref: rel_ref,
                category: "missing_source".into(),
                reason: "missing source_url in [wrap-file]".into(),
            });
            continue;
        };
        let Some(source_url) = validate_https_url(raw_url).filter(|u| has_supported_archive_ext(u))
        else {
            quarantine.push(QuarantineEntry {
                ecosystem: Ecosystem::Wrapdb,
                upstream_name: stem.to_owned(),
                version: None,
                upstream_ref: rel_ref,
                category: "unsupported_archive".into(),
                reason: format!("unsupported WrapDB archive URL {raw_url}"),
            });
            continue;
        };
        let Some(sha256) = props.get("source_hash").filter(|h| is_hex(h, 64)) else {
            quarantine.push(QuarantineEntry {
                ecosystem: Ecosystem::Wrapdb,
                upstream_name: stem.to_owned(),
                version: None,
                upstream_ref: rel_ref,
                category: "invalid_checksum".into(),
                reason: "missing or invalid source_hash SHA-256".into(),
            });
            continue;
        };

        // Determine version from releases.json or directory name (e.g. `inih-r58` or `fmt-10.2.1`).
        let raw_ver = releases
            .get(stem)
            .and_then(|r| r.versions.first())
            .map(|v| v.split('-').next().unwrap_or(v).to_owned())
            .or_else(|| {
                props
                    .get("directory")
                    .and_then(|d| d.strip_prefix(&format!("{stem}-")).map(ToOwned::to_owned))
            });
        let Some(raw_ver) = raw_ver else {
            quarantine.push(QuarantineEntry {
                ecosystem: Ecosystem::Wrapdb,
                upstream_name: stem.to_owned(),
                version: None,
                upstream_ref: rel_ref,
                category: "missing_version".into(),
                reason: "could not determine version from releases.json or directory".into(),
            });
            continue;
        };
        let Some(version) = parse_semver(&raw_ver) else {
            quarantine.push(QuarantineEntry {
                ecosystem: Ecosystem::Wrapdb,
                upstream_name: stem.to_owned(),
                version: Some(raw_ver.clone()),
                upstream_ref: rel_ref,
                category: "non_semver".into(),
                reason: format!("non-SemVer WrapDB version {raw_ver:?}"),
            });
            continue;
        };

        let raw_lic = props
            .get("license")
            .or_else(|| known_licenses.get(stem))
            .cloned();
        let Some(license) = raw_lic.as_deref().and_then(normalize_license) else {
            quarantine.push(QuarantineEntry {
                ecosystem: Ecosystem::Wrapdb,
                upstream_name: stem.to_owned(),
                version: Some(raw_ver),
                upstream_ref: rel_ref,
                category: "missing_license".into(),
                reason: "WrapDB wrap has no verified SPDX license".into(),
            });
            continue;
        };

        let _ = releases.get(stem).map(|r| &r.dependency_names);

        candidates.push(RawCandidate {
            ecosystem: Ecosystem::Wrapdb,
            upstream_name: stem.to_owned(),
            upstream_url: upstream_url.to_owned(),
            upstream_ref: rel_ref,
            upstream_revision: upstream_revision.to_owned(),
            version,
            license,
            homepage: None,
            repo_url: None,
            repology_project: None,
            language: None,
            source_url,
            sha256: Some(sha256.to_ascii_lowercase()),
            sha512: None,
            sha1: None,
            allow_unpinned: false,
            backend: Backend::Meson,
            detect_backend: false,
            options: BTreeMap::new(),
            patches: Vec::new(),
            dependencies: Vec::new(),
            features: BTreeMap::new(),
            faithfulness: 80,
        });
    }
    Ok(())
}

fn parse_wrap_ini(text: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let mut in_wrap_file = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_wrap_file = trimmed == "[wrap-file]";
            continue;
        }
        if in_wrap_file {
            if let Some((k, v)) = trimmed.split_once('=') {
                map.insert(k.trim().to_owned(), v.trim().to_owned());
            }
        }
    }
    map
}
