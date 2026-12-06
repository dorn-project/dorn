//! Static build2/cppget (`packages.manifest`) importer.

use std::{collections::BTreeMap, fs, path::Path};

use dorn_core::VersionReq;
use dorn_index::Backend;

use crate::{
    archive::has_supported_archive_ext,
    model::{
        Ecosystem, QuarantineEntry, RawCandidate, RawDependency, is_hex, normalize_homepage,
        parse_semver, validate_https_url,
    },
    spdx_norm::normalize_license,
};

/// Scan a build2/cppget `packages.manifest` file (or a directory containing `packages.manifest`).
///
/// `upstream_url` should be the channel base URL (e.g. `https://pkg.cppget.org/1/stable`)
/// used to resolve relative `location:` paths to HTTPS archive URLs.
// shortcut: takes `ecosystem` parameter until Session P adds `Ecosystem::Cppget` to `model.rs`
// and decides backend mapping for build2-repackaged archives (currently `Backend::Recipe`).
pub fn scan_cppget(
    root: &Path,
    upstream_url: &str,
    upstream_revision: &str,
    ecosystem: Ecosystem,
    candidates: &mut Vec<RawCandidate>,
    quarantine: &mut Vec<QuarantineEntry>,
) -> Result<(), String> {
    let manifest_path = if root.is_file() {
        root.to_path_buf()
    } else if root.join("packages.manifest").is_file() {
        root.join("packages.manifest")
    } else {
        return Err(format!(
            "missing cppget packages.manifest in {}",
            root.display()
        ));
    };

    let rel_ref = manifest_path
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_else(|| "packages.manifest".into());
    let text = fs::read_to_string(&manifest_path)
        .map_err(|e| format!("read {}: {e}", manifest_path.display()))?;
    let base_url = upstream_url.trim_end_matches('/');

    for block in parse_manifest_blocks(&text) {
        let Some(pkg_name) = block.first("name") else {
            continue;
        };
        parse_cppget_block(
            pkg_name,
            &rel_ref,
            &block,
            base_url,
            upstream_url,
            upstream_revision,
            ecosystem,
            candidates,
            quarantine,
        );
    }
    Ok(())
}

#[derive(Default)]
struct ManifestBlock {
    fields: BTreeMap<String, Vec<String>>,
}

impl ManifestBlock {
    fn first(&self, key: &str) -> Option<&str> {
        self.fields.get(key)?.first().map(String::as_str)
    }

    fn all(&self, key: &str) -> &[String] {
        self.fields.get(key).map_or(&[], Vec::as_slice)
    }
}

fn parse_manifest_blocks(text: &str) -> Vec<ManifestBlock> {
    let mut blocks = Vec::new();
    let mut cur = ManifestBlock::default();
    let mut in_multiline = false;

    for raw_line in text.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line == ":" {
            if !cur.fields.is_empty() {
                blocks.push(cur);
                cur = ManifestBlock::default();
            }
            in_multiline = false;
            continue;
        }
        if in_multiline {
            if line == "\\" {
                in_multiline = false;
            }
            continue;
        }
        if line.starts_with('\\') {
            in_multiline = true;
            continue;
        }
        if line.is_empty() || line.starts_with('#') || line.starts_with(": ") {
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim();
            if !key.is_empty()
                && key
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            {
                cur.fields
                    .entry(key.to_owned())
                    .or_default()
                    .push(v.trim().to_owned());
            }
        }
    }
    if !cur.fields.is_empty() {
        blocks.push(cur);
    }
    blocks
}

#[allow(clippy::too_many_arguments)]
fn parse_cppget_block(
    pkg_name: &str,
    rel_ref: &str,
    block: &ManifestBlock,
    base_url: &str,
    upstream_url: &str,
    upstream_revision: &str,
    ecosystem: Ecosystem,
    candidates: &mut Vec<RawCandidate>,
    quarantine: &mut Vec<QuarantineEntry>,
) {
    let raw_ver = block.first("version").map(ToOwned::to_owned);
    let push_q = |quarantine: &mut Vec<QuarantineEntry>, cat: &str, reason: String| {
        quarantine.push(QuarantineEntry {
            ecosystem,
            upstream_name: pkg_name.to_owned(),
            version: raw_ver.clone(),
            upstream_ref: format!("{rel_ref}#{pkg_name}"),
            category: cat.into(),
            reason,
        });
    };

    // Skip executables, test suites, and examples (not C/C++ libraries).
    if let Some(pkg_type) = block.first("type") {
        let primary = pkg_type.split(',').next().unwrap_or(pkg_type).trim();
        if matches!(primary, "exe" | "tests" | "examples") {
            push_q(
                quarantine,
                "non_library",
                format!("cppget package type is {pkg_type:?}"),
            );
            return;
        }
    }

    // Skip explicitly non-C/C++ packages.
    let langs = block.all("language");
    if !langs.is_empty() {
        let has_cpp = langs.iter().any(|l| {
            let base = l.split('=').next().unwrap_or(l).trim().to_ascii_lowercase();
            matches!(base.as_str(), "c" | "c++")
        });
        if !has_cpp {
            push_q(
                quarantine,
                "non_cpp",
                format!("cppget language is not C/C++: {langs:?}"),
            );
            return;
        }
    }

    let Some(ver_str) = raw_ver.as_deref() else {
        push_q(
            quarantine,
            "missing_version",
            "manifest block missing version".into(),
        );
        return;
    };
    let Some(version) = parse_semver(ver_str) else {
        push_q(
            quarantine,
            "non_semver",
            format!("non-SemVer cppget version {ver_str:?}"),
        );
        return;
    };

    // build2 licenses often append `; <comment>` after the SPDX expression.
    let raw_lic = block
        .first("license")
        .map(|s| s.split(';').next().unwrap_or(s).trim());
    let Some(raw_lic) = raw_lic else {
        push_q(
            quarantine,
            "missing_license",
            "manifest block missing license".into(),
        );
        return;
    };
    let Some(license) = normalize_license(raw_lic) else {
        push_q(
            quarantine,
            "invalid_license",
            format!("non-SPDX cppget license {raw_lic:?}"),
        );
        return;
    };

    let Some(location) = block.first("location") else {
        push_q(
            quarantine,
            "missing_source",
            "manifest block missing location".into(),
        );
        return;
    };
    let joined_url = format!("{base_url}/{}", location.trim_start_matches('/'));
    let Some(source_url) = validate_https_url(&joined_url).filter(|u| has_supported_archive_ext(u))
    else {
        push_q(
            quarantine,
            "unsupported_archive",
            format!("unsupported cppget archive URL {joined_url}"),
        );
        return;
    };

    let Some(sha256) = block.first("sha256sum").filter(|h| is_hex(h, 64)) else {
        push_q(
            quarantine,
            "invalid_checksum",
            "missing or invalid sha256sum in cppget manifest".into(),
        );
        return;
    };

    let homepage = block.first("url").and_then(normalize_homepage);
    let language = langs
        .first()
        .map(|l| l.split('=').next().unwrap_or(l).trim().to_ascii_lowercase());

    let mut deps: Vec<RawDependency> = Vec::new();
    for dep_line in block.all("depends") {
        if let Some(dep_name) = parse_cppget_dep(dep_line) {
            if !deps.iter().any(|d| d.upstream_name == dep_name) {
                deps.push(RawDependency {
                    upstream_name: dep_name,
                    req: VersionReq::STAR,
                    cfg: None,
                    features: Vec::new(),
                    optional: false,
                    default_features: true,
                });
            }
        }
    }

    candidates.push(RawCandidate {
        ecosystem,
        upstream_name: pkg_name.to_owned(),
        upstream_url: upstream_url.to_owned(),
        upstream_ref: format!("{rel_ref}#{pkg_name}"),
        upstream_revision: upstream_revision.to_owned(),
        version,
        license,
        homepage,
        language,
        source_url,
        sha256: Some(sha256.to_ascii_lowercase()),
        sha512: None,
        // shortcut: pkg.cppget.org tarballs are build2 packages and dorn_index::Backend has no Build2 variant yet.
        backend: Backend::Recipe,
        options: BTreeMap::new(),
        patches: Vec::new(),
        dependencies: deps,
        features: BTreeMap::new(),
        faithfulness: 50,
    });
}

fn parse_cppget_dep(raw: &str) -> Option<String> {
    // Strip trailing comment after `;`
    let spec = raw.split(';').next().unwrap_or(raw).trim();
    if spec.is_empty() || spec.starts_with('?') {
        // Skip conditional / test-only dependencies.
        return None;
    }
    let rest = spec.strip_prefix('*').map_or(spec, str::trim_start);
    // Take first token before whitespace or constraint operator.
    let name = rest
        .split(|c: char| c.is_whitespace() || matches!(c, '^' | '~' | '=' | '<' | '>' | '('))
        .next()?
        .trim();
    if matches!(name, "" | "build2" | "bpkg" | "bdep") {
        return None;
    }
    Some(name.to_owned())
}
