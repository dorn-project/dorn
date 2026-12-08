//! Static cget (`recipes/<name>/package.txt` or `recipes/<owner>/<repo>/package.txt`) importer.

use std::{collections::BTreeMap, fs, path::Path};

use dorn_core::VersionReq;
use dorn_index::Backend;

use crate::{
    archive::{archive_stem, has_supported_archive_ext},
    model::{
        Ecosystem, QuarantineEntry, RawCandidate, RawDependency, is_hex, normalize_homepage,
        parse_semver, validate_source_url,
    },
};

/// Scan a `pfultz2/cget-recipes` checkout (`<root>/recipes/`).
///
/// cget recipes do not embed SPDX licenses; verified licenses may be supplied via
/// `known_licenses` (keyed by `<owner>/<repo>` or `<name>`). Unpinned branch refs
/// (`@master`, `@main`, etc.) and custom `-X build.cmake` overlays
/// are quarantined.
pub fn scan_cget(
    root: &Path,
    upstream_url: &str,
    upstream_revision: &str,
    known_licenses: &BTreeMap<String, String>,
    candidates: &mut Vec<RawCandidate>,
    quarantine: &mut Vec<QuarantineEntry>,
) -> Result<(), String> {
    let ecosystem = Ecosystem::Cget;
    let recipes_dir = root.join("recipes");
    if !recipes_dir.is_dir() {
        return Err(format!("missing recipes/ directory in {}", root.display()));
    }

    let mut recipe_dirs: Vec<(String, std::path::PathBuf)> = Vec::new();
    let mut top: Vec<_> = fs::read_dir(&recipes_dir)
        .map_err(|e| format!("read {}: {e}", recipes_dir.display()))?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .collect();
    top.sort_by_key(|e| e.file_name());

    for entry in top {
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.path().join("package.txt").is_file() {
            recipe_dirs.push((name, entry.path()));
        } else {
            let mut subs: Vec<_> = fs::read_dir(entry.path())
                .map_err(|e| format!("read {}: {e}", entry.path().display()))?
                .filter_map(|e| e.ok())
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .collect();
            subs.sort_by_key(|e| e.file_name());
            for sub in subs {
                if sub.path().join("package.txt").is_file() {
                    let sub_name = sub.file_name().to_string_lossy().into_owned();
                    recipe_dirs.push((format!("{name}/{sub_name}"), sub.path()));
                }
            }
        }
    }

    for (rel_name, dir) in recipe_dirs {
        let rel_ref = format!("recipes/{rel_name}/package.txt");
        let text = match fs::read_to_string(dir.join("package.txt")) {
            Ok(t) => t,
            Err(e) => {
                quarantine.push(QuarantineEntry {
                    ecosystem,
                    upstream_name: rel_name,
                    version: None,
                    upstream_ref: rel_ref,
                    category: "parse_error".into(),
                    reason: format!("read package.txt: {e}"),
                });
                continue;
            }
        };
        let deps = read_requirements(&dir.join("requirements.txt"));
        parse_cget_recipe(
            &rel_name,
            &rel_ref,
            &text,
            deps,
            upstream_url,
            upstream_revision,
            known_licenses,
            ecosystem,
            candidates,
            quarantine,
        );
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn parse_cget_recipe(
    rel_name: &str,
    rel_ref: &str,
    text: &str,
    deps: Vec<RawDependency>,
    upstream_url: &str,
    upstream_revision: &str,
    known_licenses: &BTreeMap<String, String>,
    ecosystem: Ecosystem,
    candidates: &mut Vec<RawCandidate>,
    quarantine: &mut Vec<QuarantineEntry>,
) {
    let short_name = rel_name.rsplit('/').next().unwrap_or(rel_name);
    let push_q =
        |quarantine: &mut Vec<QuarantineEntry>, ver: Option<String>, cat: &str, reason: String| {
            quarantine.push(QuarantineEntry {
                ecosystem,
                upstream_name: short_name.to_owned(),
                version: ver,
                upstream_ref: rel_ref.to_owned(),
                category: cat.into(),
                reason,
            });
        };

    // Strip `#` comments and collect tokens from the first non-empty line.
    let line = text
        .lines()
        .map(|l| l.split('#').next().unwrap_or(l).trim())
        .find(|l| !l.is_empty());
    let Some(line) = line else {
        push_q(
            quarantine,
            None,
            "missing_source",
            "empty cget package.txt".into(),
        );
        return;
    };

    let tokens: Vec<&str> = line.split_whitespace().collect();
    let spec = tokens[0];

    let mut sha256: Option<String> = None;
    let mut invalid_hash = false;
    let mut has_custom_script = false;
    let mut options: BTreeMap<String, String> = BTreeMap::new();

    let mut i = 1;
    while i < tokens.len() {
        match tokens[i] {
            "-H" | "--hash" => {
                if let Some(val) = tokens.get(i + 1) {
                    if let Some(hex) = val.strip_prefix("sha256:") {
                        if is_hex(hex, 64) {
                            sha256 = Some(hex.to_ascii_lowercase());
                        } else {
                            invalid_hash = true;
                        }
                    }
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "-X" | "--cmake" => {
                if let Some(val) = tokens.get(i + 1) {
                    if *val != "header" {
                        has_custom_script = true;
                    }
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "-f" | "--file" => {
                has_custom_script = true;
                i += 2;
            }
            tok if tok.starts_with("-D") => {
                if let Some((k, v)) = tok[2..].split_once('=')
                    && !k.is_empty()
                    && !k.contains('$')
                    && !v.contains('$')
                {
                    options.insert(format!("cmake.{k}"), v.to_owned());
                }
                i += 1;
            }
            _ => i += 1,
        }
    }

    if has_custom_script {
        push_q(
            quarantine,
            None,
            "unsupported_patch",
            "cget recipe uses custom -X/-f build script overlay".into(),
        );
        return;
    }

    let (raw_url, raw_ver, homepage) =
        if spec.starts_with("https://") || spec.starts_with("http://") {
            let ver = extract_version_from_url(spec);
            (spec.to_owned(), ver, None)
        } else if let Some((slug, git_ref)) = spec.split_once('@') {
            if matches!(
                git_ref,
                "" | "master" | "main" | "develop" | "dev" | "HEAD" | "stable"
            ) {
                push_q(
                    quarantine,
                    None,
                    "unpinned_source",
                    format!("unpinned cget Git ref {spec:?}"),
                );
                return;
            }
            let Some((owner, repo)) = slug.split_once('/') else {
                push_q(
                    quarantine,
                    None,
                    "missing_source",
                    format!("unrecognized cget spec {spec:?}"),
                );
                return;
            };
            let url = format!("https://github.com/{owner}/{repo}/archive/{git_ref}.tar.gz");
            let hp = normalize_homepage(&format!("https://github.com/{owner}/{repo}"));
            let ver = strip_repo_prefix(git_ref, repo);
            (url, Some(ver), hp)
        } else {
            push_q(
                quarantine,
                None,
                "unpinned_source",
                format!("cget spec has no pinned tag/URL: {spec:?}"),
            );
            return;
        };

    let Some(source_url) = validate_source_url(&raw_url).filter(|u| has_supported_archive_ext(u))
    else {
        push_q(
            quarantine,
            raw_ver,
            "unsupported_archive",
            format!("unsupported cget archive URL {raw_url}"),
        );
        return;
    };

    let Some(raw_ver) = raw_ver else {
        push_q(
            quarantine,
            None,
            "missing_version",
            format!("could not extract version from cget source {spec:?}"),
        );
        return;
    };
    let Some(version) = parse_semver(&raw_ver) else {
        push_q(
            quarantine,
            Some(raw_ver.clone()),
            "non_semver",
            format!("non-SemVer cget version {raw_ver:?}"),
        );
        return;
    };

    if invalid_hash {
        push_q(
            quarantine,
            Some(raw_ver),
            "invalid_checksum",
            "invalid SHA-256 hex in cget -H flag".into(),
        );
        return;
    }
    let Some(sha256) = sha256 else {
        push_q(
            quarantine,
            Some(raw_ver),
            "missing_checksum",
            "cget package.txt missing -H sha256:<hex>".into(),
        );
        return;
    };

    let license = known_licenses
        .get(rel_name)
        .or_else(|| known_licenses.get(short_name))
        .cloned()
        .unwrap_or_default();

    candidates.push(RawCandidate {
        ecosystem,
        upstream_name: short_name.to_owned(),
        upstream_url: upstream_url.to_owned(),
        upstream_ref: rel_ref.to_owned(),
        upstream_revision: upstream_revision.to_owned(),
        version,
        license,
        homepage,
        repo_url: None,
        repology_project: None,
        language: None,
        source_url,
        source_fallback: None,
        sha256: Some(sha256),
        sha512: None,
        sha1: None,
        allow_unpinned: false,
        backend: Backend::Cmake,
        detect_backend: false,
        options,
        patches: Vec::new(),
        dependencies: deps,
        features: BTreeMap::new(),
        faithfulness: 50,
    });
}

fn read_requirements(path: &Path) -> Vec<RawDependency> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut deps = Vec::new();
    for line in text.lines() {
        let stripped = line.split('#').next().unwrap_or(line).trim();
        if stripped.is_empty() || stripped.contains("--test") {
            continue;
        }
        let raw_dep = stripped.split_whitespace().next().unwrap_or("");
        let name = raw_dep.rsplit('/').next().unwrap_or(raw_dep);
        if matches!(name, "" | "cmake" | "ninja" | "pkg-config") {
            continue;
        }
        if !deps.iter().any(|d: &RawDependency| d.upstream_name == name) {
            deps.push(RawDependency {
                upstream_name: name.to_owned(),
                req: VersionReq::STAR,
                cfg: None,
                features: Vec::new(),
                optional: false,
                default_features: true,
            });
        }
    }
    deps
}

fn strip_repo_prefix(git_ref: &str, repo: &str) -> String {
    let lower_ref = git_ref.to_ascii_lowercase();
    let lower_repo = repo.to_ascii_lowercase();
    for prefix in [
        format!("{lower_repo}-"),
        format!("{lower_repo}_"),
        "ver.".into(),
    ] {
        if lower_ref.starts_with(&prefix) {
            return git_ref[prefix.len()..].to_owned();
        }
    }
    git_ref.to_owned()
}

fn extract_version_from_url(url: &str) -> Option<String> {
    let path = url.split(['?', '#']).next()?;
    let filename = path
        .strip_suffix("/download")
        .unwrap_or(path)
        .rsplit('/')
        .next()?;
    let stem = archive_stem(filename)?;
    if parse_semver(stem).is_some() {
        return Some(stem.to_owned());
    }
    stem.match_indices('-')
        .map(|(i, _)| &stem[i + 1..])
        .find(|suffix| parse_semver(suffix).is_some())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    #[test]
    fn preserves_numeric_prerelease_in_archive_version() {
        assert_eq!(
            super::extract_version_from_url("https://example.org/demo-1.2.3-4.tar.gz").as_deref(),
            Some("1.2.3-4")
        );
    }

    #[test]
    fn extracts_versions_from_supported_direct_archive_formats() {
        for suffix in [".tar.xz", ".tar.bz2", ".tar.zst"] {
            let url = format!("https://example.org/project-1.2.3{suffix}?download=1");
            assert_eq!(
                super::extract_version_from_url(&url).as_deref(),
                Some("1.2.3")
            );
        }
    }
}
