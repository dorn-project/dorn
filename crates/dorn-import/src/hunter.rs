//! Static Hunter (`cmake/projects/<name>/hunter.cmake`) importer. Never executes CMake.

use std::{collections::BTreeMap, fs, path::Path};

use dorn_core::VersionReq;
use dorn_index::Backend;

use crate::{
    archive::has_supported_archive_ext,
    model::{
        Ecosystem, QuarantineEntry, RawCandidate, RawDependency, is_hex, normalize_homepage,
        parse_semver, validate_source_url,
    },
    spdx_norm::normalize_license,
};

/// Scan a `cpp-pm/hunter` checkout (`<root>/cmake/projects/<Name>/hunter.cmake`).
///
/// Hunter recipes do not declare SPDX licenses and store SHA-1 checksums only.
/// Verified SPDX licenses may be supplied via `known_licenses`; packages without
/// a verified license are quarantined.
pub fn scan_hunter(
    root: &Path,
    upstream_url: &str,
    upstream_revision: &str,
    known_licenses: &BTreeMap<String, String>,
    candidates: &mut Vec<RawCandidate>,
    quarantine: &mut Vec<QuarantineEntry>,
) -> Result<(), String> {
    let ecosystem = Ecosystem::Hunter;
    let projects_dir = if root.join("cmake/projects").is_dir() {
        root.join("cmake/projects")
    } else if root.join("projects").is_dir() {
        root.join("projects")
    } else {
        return Err(format!(
            "missing Hunter cmake/projects directory in {}",
            root.display()
        ));
    };

    let rel_prefix = projects_dir
        .strip_prefix(root)
        .unwrap_or(&projects_dir)
        .to_string_lossy()
        .into_owned();
    let docs_dir = root.join("docs/packages/pkg");

    let mut pkgs: Vec<_> = fs::read_dir(&projects_dir)
        .map_err(|e| format!("read {}: {e}", projects_dir.display()))?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .collect();
    pkgs.sort_by_key(|e| e.file_name());

    for entry in pkgs {
        let pkg_name = entry.file_name().to_string_lossy().into_owned();
        let cmake_path = entry.path().join("hunter.cmake");
        let rel_ref = format!("{rel_prefix}/{pkg_name}/hunter.cmake");
        if !cmake_path.is_file() {
            quarantine.push(QuarantineEntry {
                ecosystem,
                upstream_name: pkg_name,
                version: None,
                upstream_ref: rel_ref,
                category: "missing_recipe".into(),
                reason: "package directory has no hunter.cmake".into(),
            });
            continue;
        }
        let text = match fs::read_to_string(&cmake_path) {
            Ok(t) => t,
            Err(e) => {
                quarantine.push(QuarantineEntry {
                    ecosystem,
                    upstream_name: pkg_name,
                    version: None,
                    upstream_ref: rel_ref,
                    category: "parse_error".into(),
                    reason: format!("read hunter.cmake: {e}"),
                });
                continue;
            }
        };
        let homepage = read_hunter_doc_homepage(&docs_dir, &pkg_name);
        parse_hunter_cmake(
            &pkg_name,
            &rel_ref,
            &text,
            homepage,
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

#[derive(Clone, Debug)]
struct HunterVersion {
    version: String,
    url: String,
    sha1: Option<String>,
    sha256: Option<String>,
}

#[allow(clippy::too_many_arguments)]
fn parse_hunter_cmake(
    pkg_name: &str,
    rel_ref: &str,
    text: &str,
    homepage: Option<String>,
    upstream_url: &str,
    upstream_revision: &str,
    known_licenses: &BTreeMap<String, String>,
    ecosystem: Ecosystem,
    candidates: &mut Vec<RawCandidate>,
    quarantine: &mut Vec<QuarantineEntry>,
) {
    let calls = extract_cmake_calls(text);
    let mut scheme: Option<String> = None;
    let mut versions: Vec<HunterVersion> = Vec::new();
    let mut deps: Vec<RawDependency> = Vec::new();
    let mut options: BTreeMap<String, String> = BTreeMap::new();

    for (func, args) in calls {
        match func.as_str() {
            "hunter_pick_scheme" => {
                if let Some(pos) = args.iter().position(|a| a == "DEFAULT") {
                    if let Some(s) = args.get(pos + 1) {
                        scheme = Some(s.clone());
                    }
                }
            }
            "hunter_add_version" => {
                if let Some(v) = parse_hunter_version(&args) {
                    versions.push(v);
                }
            }
            "hunter_add_package" => {
                if let Some(dep) = args.first() {
                    if !dep.is_empty()
                        && !dep.contains('$')
                        && !deps.iter().any(|d| d.upstream_name == *dep)
                    {
                        deps.push(RawDependency {
                            upstream_name: dep.clone(),
                            req: VersionReq::STAR,
                            cfg: None,
                            features: Vec::new(),
                            optional: false,
                            default_features: true,
                        });
                    }
                }
            }
            "hunter_cmake_args" => {
                if let Some(pos) = args.iter().position(|a| a == "CMAKE_ARGS") {
                    for arg in &args[pos + 1..] {
                        if let Some((k, v)) = arg.split_once('=') {
                            if !k.is_empty()
                                && !k.contains('$')
                                && !v.contains('$')
                                && !matches!(k, "DEPENDS_ON_PACKAGES" | "PKGCONFIG_EXPORT_TARGETS")
                            {
                                options.insert(format!("cmake.{k}"), v.to_owned());
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    let push_q =
        |quarantine: &mut Vec<QuarantineEntry>, ver: Option<String>, cat: &str, reason: String| {
            quarantine.push(QuarantineEntry {
                ecosystem,
                upstream_name: pkg_name.to_owned(),
                version: ver,
                upstream_ref: rel_ref.to_owned(),
                category: cat.into(),
                reason,
            });
        };

    let backend = match scheme.as_deref() {
        Some("url_sha1_cmake") => Backend::Cmake,
        Some("url_sha1_autotools") => Backend::Autotools,
        Some("url_sha1_pip") => {
            push_q(
                quarantine,
                None,
                "non_cpp",
                "Hunter scheme url_sha1_pip is a Python package".into(),
            );
            return;
        }
        Some(s) if s.starts_with("url_sha1_unpack") => {
            push_q(
                quarantine,
                None,
                "binary_or_unpack_only",
                format!("Hunter scheme {s} is unpack-only/binary"),
            );
            return;
        }
        Some(s) => {
            push_q(
                quarantine,
                None,
                "unsupported_backend",
                format!("unsupported Hunter scheme {s}"),
            );
            return;
        }
        None => {
            push_q(
                quarantine,
                None,
                "unsupported_backend",
                "hunter.cmake missing hunter_pick_scheme(DEFAULT ...)".into(),
            );
            return;
        }
    };

    if backend != Backend::Cmake {
        options.clear();
    }

    let raw_lic = known_licenses
        .get(pkg_name)
        .or_else(|| known_licenses.get(&pkg_name.to_ascii_lowercase()))
        .cloned();
    let Some(license) = raw_lic.as_deref().and_then(normalize_license) else {
        push_q(
            quarantine,
            None,
            "missing_license",
            "Hunter recipe has no verified SPDX license".into(),
        );
        return;
    };

    if versions.is_empty() {
        push_q(
            quarantine,
            None,
            "missing_source",
            "hunter.cmake has no static hunter_add_version() entries".into(),
        );
        return;
    }

    for hv in versions {
        let Some(version) = parse_semver(&hv.version) else {
            push_q(
                quarantine,
                Some(hv.version.clone()),
                "non_semver",
                format!("non-SemVer Hunter version {:?}", hv.version),
            );
            continue;
        };
        let Some(source_url) =
            validate_source_url(&hv.url).filter(|u| has_supported_archive_ext(u))
        else {
            push_q(
                quarantine,
                Some(hv.version),
                "unsupported_archive",
                format!("unsupported Hunter archive URL {}", hv.url),
            );
            continue;
        };
        if hv.sha256.is_none() && hv.sha1.is_none() {
            push_q(
                quarantine,
                Some(hv.version),
                "invalid_checksum",
                "missing or invalid SHA-1/SHA-256 in hunter_add_version()".into(),
            );
            continue;
        }
        candidates.push(RawCandidate {
            ecosystem,
            upstream_name: pkg_name.to_owned(),
            upstream_url: upstream_url.to_owned(),
            upstream_ref: rel_ref.to_owned(),
            upstream_revision: upstream_revision.to_owned(),
            version,
            license: license.clone(),
            homepage: homepage.clone(),
            repo_url: None,
            repology_project: None,
            language: None,
            source_url,
            sha256: hv.sha256,
            sha512: None,
            sha1: hv.sha1,
            allow_unpinned: false,
            backend,
            detect_backend: false,
            options: options.clone(),
            patches: Vec::new(),
            dependencies: deps.clone(),
            features: BTreeMap::new(),
            faithfulness: 55,
        });
    }
}

fn parse_hunter_version(args: &[String]) -> Option<HunterVersion> {
    let mut version = None;
    let mut url = None;
    let mut sha1 = None;
    let mut sha256 = None;
    let mut i = 0;
    while i + 1 < args.len() {
        match args[i].as_str() {
            "VERSION" => {
                version = Some(args[i + 1].clone());
                i += 2;
            }
            "URL" => {
                url = Some(args[i + 1].clone());
                i += 2;
            }
            "SHA1" => {
                if is_hex(&args[i + 1], 40) {
                    sha1 = Some(args[i + 1].to_ascii_lowercase());
                }
                i += 2;
            }
            "SHA256" => {
                if is_hex(&args[i + 1], 64) {
                    sha256 = Some(args[i + 1].to_ascii_lowercase());
                }
                i += 2;
            }
            _ => i += 1,
        }
    }
    Some(HunterVersion {
        version: version?,
        url: url?,
        sha1,
        sha256,
    })
}

/// Extract `Official <https://...>` homepage link from `docs/packages/pkg/<Name>.rst` if present.
fn read_hunter_doc_homepage(docs_dir: &Path, pkg_name: &str) -> Option<String> {
    let rst = fs::read_to_string(docs_dir.join(format!("{pkg_name}.rst"))).ok()?;
    for line in rst.lines() {
        if let Some(rest) = line
            .find("`Official")
            .map(|idx| &line[idx..])
            .and_then(|s| s.split_once('<'))
            .map(|(_, r)| r)
            .and_then(|r| r.split_once('>'))
            .map(|(u, _)| u)
        {
            if let Some(hp) = normalize_homepage(rest) {
                return Some(hp);
            }
        }
    }
    None
}

/// Minimal static CMake call extractor: returns `(lowercase_fn_name, args)` pairs.
fn extract_cmake_calls(text: &str) -> Vec<(String, Vec<String>)> {
    let mut cleaned = String::with_capacity(text.len());
    for line in text.lines() {
        cleaned.push_str(strip_cmake_comment(line));
        cleaned.push('\n');
    }

    let bytes = cleaned.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let ident = &cleaned[start..i];
            let mut j = i;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'(' {
                let (args, next_idx) = parse_cmake_args(&cleaned, j + 1);
                out.push((ident.to_ascii_lowercase(), args));
                i = next_idx;
                continue;
            }
        } else {
            i += 1;
        }
    }
    out
}

fn parse_cmake_args(s: &str, start: usize) -> (Vec<String>, usize) {
    let bytes = s.as_bytes();
    let mut args = Vec::new();
    let mut i = start;
    let mut depth = 1usize;

    while i < bytes.len() && depth > 0 {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        match bytes[i] {
            b')' => {
                depth -= 1;
                i += 1;
            }
            b'(' => {
                depth += 1;
                i += 1;
            }
            b'"' => {
                i += 1;
                let mut tok = String::new();
                while i < bytes.len() && bytes[i] != b'"' {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        tok.push(bytes[i + 1] as char);
                        i += 2;
                    } else {
                        tok.push(bytes[i] as char);
                        i += 1;
                    }
                }
                if i < bytes.len() {
                    i += 1;
                }
                args.push(tok);
            }
            _ => {
                let tok_start = i;
                while i < bytes.len()
                    && !bytes[i].is_ascii_whitespace()
                    && bytes[i] != b')'
                    && bytes[i] != b'('
                {
                    i += 1;
                }
                args.push(s[tok_start..i].to_owned());
            }
        }
    }
    (args, i)
}

fn strip_cmake_comment(line: &str) -> &str {
    let mut in_quotes = false;
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if in_quotes {
            if bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            if bytes[i] == b'"' {
                in_quotes = false;
            }
        } else if bytes[i] == b'"' {
            in_quotes = true;
        } else if bytes[i] == b'#' {
            return &line[..i];
        }
        i += 1;
    }
    line
}
