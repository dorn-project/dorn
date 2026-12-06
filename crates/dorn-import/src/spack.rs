//! Static Spack (`packages/<name>/package.py`) importer. Never executes Python.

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

/// Scan a Spack builtin packages directory (`<root>/var/spack/repos/builtin/packages/` or `<root>/packages/`).
pub fn scan_spack(
    root: &Path,
    upstream_url: &str,
    upstream_revision: &str,
    candidates: &mut Vec<RawCandidate>,
    quarantine: &mut Vec<QuarantineEntry>,
) -> Result<(), String> {
    let packages_dir = if root.join("var/spack/repos/builtin/packages").is_dir() {
        root.join("var/spack/repos/builtin/packages")
    } else if root.join("repos/spack_repo/builtin/packages").is_dir() {
        root.join("repos/spack_repo/builtin/packages")
    } else if root.join("packages").is_dir() {
        root.join("packages")
    } else {
        return Err(format!(
            "missing Spack packages directory in {}",
            root.display()
        ));
    };

    let rel_prefix = packages_dir
        .strip_prefix(root)
        .unwrap_or(&packages_dir)
        .to_string_lossy()
        .into_owned();

    let mut pkgs: Vec<_> = fs::read_dir(&packages_dir)
        .map_err(|e| format!("read {}: {e}", packages_dir.display()))?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .collect();
    pkgs.sort_by_key(|e| e.file_name());

    for entry in pkgs {
        let pkg_name = entry.file_name().to_string_lossy().into_owned();
        let py_path = entry.path().join("package.py");
        if !py_path.is_file() {
            continue;
        }
        let rel_ref = format!("{rel_prefix}/{pkg_name}/package.py");
        let text = match fs::read_to_string(&py_path) {
            Ok(t) => t,
            Err(e) => {
                quarantine.push(QuarantineEntry {
                    ecosystem: Ecosystem::Spack,
                    upstream_name: pkg_name,
                    version: None,
                    upstream_ref: rel_ref,
                    category: "parse_error".into(),
                    reason: format!("read package.py: {e}"),
                });
                continue;
            }
        };
        parse_spack_package(
            &pkg_name,
            &rel_ref,
            &text,
            upstream_url,
            upstream_revision,
            candidates,
            quarantine,
        );
    }
    Ok(())
}

fn parse_spack_package(
    pkg_name: &str,
    rel_ref: &str,
    text: &str,
    upstream_url: &str,
    upstream_revision: &str,
    candidates: &mut Vec<RawCandidate>,
    quarantine: &mut Vec<QuarantineEntry>,
) {
    let mut backend = None;
    let mut homepage = None;
    let mut url_template: Option<String> = None;
    let mut raw_license = None;
    let mut versions: Vec<(String, String)> = Vec::new();
    let mut deps: Vec<RawDependency> = Vec::new();
    let mut has_custom_override = false;
    let mut has_patches = false;

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with("class ") && trimmed.ends_with(':') {
            if let Some(bases) = trimmed
                .split_once('(')
                .and_then(|(_, r)| r.split_once(')'))
                .map(|(b, _)| b)
            {
                let base_list: Vec<&str> = bases.split(',').map(str::trim).collect();
                if base_list.contains(&"CMakePackage") && base_list.len() == 1 {
                    backend = Some(Backend::Cmake);
                } else if base_list.contains(&"MesonPackage") && base_list.len() == 1 {
                    backend = Some(Backend::Meson);
                } else if base_list.contains(&"AutotoolsPackage") && base_list.len() == 1 {
                    backend = Some(Backend::Autotools);
                }
            }
        } else if let Some(val) = attr_str(trimmed, "homepage") {
            homepage = normalize_homepage(val);
        } else if let Some(val) = attr_str(trimmed, "url") {
            url_template = Some(val.to_owned());
        } else if let Some(rest) = trimmed.strip_prefix("license(") {
            if let Some(first) = rest.split([',', ')']).next().and_then(py_str) {
                raw_license = Some(first.to_owned());
            }
        } else if let Some(rest) = trimmed.strip_prefix("version(") {
            if let Some((ver, sha)) = parse_spack_version(rest) {
                versions.push((ver, sha));
            }
        } else if let Some(rest) = trimmed.strip_prefix("depends_on(") {
            // Only accept unconditional library dependencies (skip build-only/compiler deps).
            if rest.contains("when=") {
                continue;
            }
            if rest.contains("type=\"build\"") || rest.contains("type='build'") {
                continue;
            }
            if let Some(dep_raw) = rest.split([',', ')']).next().and_then(py_str) {
                let dep_name = dep_raw.split(['@', '+', '~', ' ']).next().unwrap_or("");
                if matches!(
                    dep_name,
                    "" | "c"
                        | "cxx"
                        | "fortran"
                        | "cmake"
                        | "meson"
                        | "ninja"
                        | "pkgconfig"
                        | "gmake"
                ) {
                    continue;
                }
                if !deps.iter().any(|d| d.upstream_name == dep_name) {
                    deps.push(RawDependency {
                        upstream_name: dep_name.to_owned(),
                        req: VersionReq::STAR,
                        cfg: None,
                        features: Vec::new(),
                        optional: false,
                        default_features: true,
                    });
                }
            }
        } else if trimmed.starts_with("patch(") {
            has_patches = true;
        } else if trimmed.starts_with("def cmake_args(")
            || trimmed.starts_with("def meson_args(")
            || trimmed.starts_with("def configure_args(")
            || trimmed.starts_with("def patch(")
            || trimmed.starts_with("def install(")
            || trimmed.starts_with("def build(")
            || trimmed.starts_with("def edit(")
        {
            has_custom_override = true;
        }
    }

    let push_q =
        |quarantine: &mut Vec<QuarantineEntry>, ver: Option<String>, cat: &str, reason: String| {
            quarantine.push(QuarantineEntry {
                ecosystem: Ecosystem::Spack,
                upstream_name: pkg_name.to_owned(),
                version: ver,
                upstream_ref: rel_ref.to_owned(),
                category: cat.into(),
                reason,
            });
        };

    let Some(backend) = backend else {
        push_q(
            quarantine,
            None,
            "unsupported_backend",
            "Spack class is not a pure CMakePackage/MesonPackage/AutotoolsPackage".into(),
        );
        return;
    };
    if has_custom_override {
        push_q(
            quarantine,
            None,
            "dynamic_recipe",
            "package.py overrides build/args/patch/install methods".into(),
        );
        return;
    }
    if has_patches {
        push_q(
            quarantine,
            None,
            "unsupported_patch",
            "package.py declares Spack patches".into(),
        );
        return;
    }
    let Some(raw_lic) = raw_license else {
        push_q(
            quarantine,
            None,
            "missing_license",
            "package.py missing license() declaration".into(),
        );
        return;
    };
    let Some(license) = normalize_license(&raw_lic) else {
        push_q(
            quarantine,
            None,
            "invalid_license",
            format!("non-SPDX Spack license {raw_lic:?}"),
        );
        return;
    };
    let Some(url_tmpl) = url_template else {
        push_q(
            quarantine,
            None,
            "missing_source",
            "package.py missing static url attribute".into(),
        );
        return;
    };
    if versions.is_empty() {
        push_q(
            quarantine,
            None,
            "missing_source",
            "package.py has no static version(..., sha256=...) entries".into(),
        );
        return;
    }

    // Extract the reference version embedded in `url = "..."` to substitute cleanly.
    let ref_ver = versions
        .iter()
        .map(|(v, _)| v.as_str())
        .find(|v| url_tmpl.contains(v))
        .map(ToOwned::to_owned);

    for (raw_ver, sha256) in versions {
        let Some(version) = parse_semver(&raw_ver) else {
            push_q(
                quarantine,
                Some(raw_ver.clone()),
                "non_semver",
                format!("non-SemVer Spack version {raw_ver:?}"),
            );
            continue;
        };
        let derived_url = match &ref_ver {
            Some(rv) => url_tmpl.replace(rv, &raw_ver),
            None => continue,
        };
        let Some(source_url) =
            validate_https_url(&derived_url).filter(|u| has_supported_archive_ext(u))
        else {
            push_q(
                quarantine,
                Some(raw_ver),
                "unsupported_archive",
                format!("unsupported Spack archive URL {derived_url}"),
            );
            continue;
        };
        candidates.push(RawCandidate {
            ecosystem: Ecosystem::Spack,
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
            sha256: Some(sha256),
            sha512: None,
            sha1: None,
            allow_unpinned: false,
            backend,
            detect_backend: false,
            options: BTreeMap::new(),
            patches: Vec::new(),
            dependencies: deps.clone(),
            features: BTreeMap::new(),
            faithfulness: 60,
        });
    }
}

fn attr_str<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let (lhs, rhs) = line.split_once('=')?;
    if lhs.trim() != key {
        return None;
    }
    py_str(rhs.trim())
}

fn py_str(s: &str) -> Option<&str> {
    let q = s.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let inner = s[1..].strip_suffix(q)?;
    if inner.contains(q) || inner.contains('\\') {
        return None;
    }
    Some(inner)
}

fn parse_spack_version(rest: &str) -> Option<(String, String)> {
    let inside = rest.strip_suffix(')')?;
    let mut parts = inside.split(',');
    let ver = py_str(parts.next()?.trim())?;
    for part in parts {
        let p = part.trim();
        if let Some(rhs) = p.strip_prefix("sha256=") {
            if let Some(sha) = py_str(rhs.trim()).filter(|s| is_hex(s, 64)) {
                return Some((ver.to_owned(), sha.to_ascii_lowercase()));
            }
        }
    }
    None
}
