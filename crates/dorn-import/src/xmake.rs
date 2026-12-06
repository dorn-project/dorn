//! Static Xmake (`xmake-repo/packages/<letter>/<name>/xmake.lua`) importer. Never executes Lua.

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

/// Scan an `xmake-io/xmake-repo` checkout (`<root>/packages/<letter>/<name>/xmake.lua`).
pub fn scan_xmake(
    root: &Path,
    upstream_url: &str,
    upstream_revision: &str,
    candidates: &mut Vec<RawCandidate>,
    quarantine: &mut Vec<QuarantineEntry>,
) -> Result<(), String> {
    let packages_dir = root.join("packages");
    if !packages_dir.is_dir() {
        return Err(format!("missing packages/ directory in {}", root.display()));
    }
    let mut letters: Vec<_> = fs::read_dir(&packages_dir)
        .map_err(|e| format!("read {}: {e}", packages_dir.display()))?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .collect();
    letters.sort_by_key(|e| e.file_name());

    for letter_entry in letters {
        let letter = letter_entry.file_name().to_string_lossy().into_owned();
        let mut pkgs: Vec<_> = fs::read_dir(letter_entry.path())
            .map_err(|e| format!("read {}: {e}", letter_entry.path().display()))?
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .collect();
        pkgs.sort_by_key(|e| e.file_name());

        for pkg_entry in pkgs {
            let pkg_name = pkg_entry.file_name().to_string_lossy().into_owned();
            let lua_path = pkg_entry.path().join("xmake.lua");
            if !lua_path.is_file() {
                continue;
            }
            let rel_ref = format!("packages/{letter}/{pkg_name}/xmake.lua");
            let text = match fs::read_to_string(&lua_path) {
                Ok(t) => t,
                Err(e) => {
                    quarantine.push(QuarantineEntry {
                        ecosystem: Ecosystem::Xmake,
                        upstream_name: pkg_name,
                        version: None,
                        upstream_ref: rel_ref,
                        category: "parse_error".into(),
                        reason: format!("read xmake.lua: {e}"),
                    });
                    continue;
                }
            };
            parse_xmake_lua(
                &pkg_name,
                &rel_ref,
                &text,
                upstream_url,
                upstream_revision,
                candidates,
                quarantine,
            );
        }
    }
    Ok(())
}

fn parse_xmake_lua(
    pkg_name: &str,
    rel_ref: &str,
    text: &str,
    upstream_url: &str,
    upstream_revision: &str,
    candidates: &mut Vec<RawCandidate>,
    quarantine: &mut Vec<QuarantineEntry>,
) {
    let mut homepage = None;
    let mut raw_license = None;
    let mut url_templates: Vec<String> = Vec::new();
    let mut versions: Vec<(String, String)> = Vec::new();
    let mut deps: Vec<RawDependency> = Vec::new();
    let mut has_patches = false;
    let mut has_custom_script = false;
    let mut backend = None;
    let mut options: BTreeMap<String, String> = BTreeMap::new();

    for line in text.lines() {
        let trimmed = strip_lua_comment(line).trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(arg) = call_single_str(trimmed, "set_homepage") {
            homepage = normalize_homepage(arg);
        } else if let Some(arg) = call_single_str(trimmed, "set_license") {
            raw_license = Some(arg.to_owned());
        } else if let Some(args) = call_str_args(trimmed, "add_urls") {
            for u in args {
                if u.starts_with("https://") {
                    url_templates.push(u.to_owned());
                }
            }
        } else if let Some(args) = call_str_args(trimmed, "add_versions") {
            if args.len() == 2 && is_hex(args[1], 64) {
                versions.push((args[0].to_owned(), args[1].to_ascii_lowercase()));
            }
        } else if let Some(args) = call_str_args(trimmed, "add_deps") {
            for dep in args {
                // Skip build tool deps (cmake, meson, ninja, pkg-config)
                let base = dep.split_whitespace().next().unwrap_or(dep);
                if matches!(
                    base,
                    "cmake"
                        | "meson"
                        | "ninja"
                        | "autoconf"
                        | "automake"
                        | "libtool"
                        | "pkg-config"
                        | "m4"
                ) {
                    continue;
                }
                if !deps.iter().any(|d| d.upstream_name == base) {
                    deps.push(RawDependency {
                        upstream_name: base.to_owned(),
                        req: VersionReq::STAR,
                        cfg: None,
                        features: Vec::new(),
                        optional: false,
                        default_features: true,
                    });
                }
            }
        } else if trimmed.starts_with("add_patches(") {
            has_patches = true;
        }
        if trimmed.contains("io.replace(")
            || trimmed.contains("io.writefile(")
            || trimmed.contains("os.cp(")
            || trimmed.contains("os.vrun(")
            || trimmed.contains("package.tools.xmake")
        {
            has_custom_script = true;
        }
        if trimmed.contains("package.tools.cmake") {
            backend = Some(Backend::Cmake);
        } else if trimmed.contains("package.tools.meson") && backend.is_none() {
            backend = Some(Backend::Meson);
        } else if trimmed.contains("package.tools.autoconf") && backend.is_none() {
            backend = Some(Backend::Autotools);
        }
        // Extract static table.insert(configs, "-DFOO=BAR") for cmake
        if trimmed.contains("table.insert(configs,") {
            if let Some(arg) = trimmed
                .split_once("table.insert(configs,")
                .and_then(|(_, rest)| rest.trim().strip_suffix(')'))
                .and_then(lua_str_lit)
            {
                if let Some((k, v)) = arg.strip_prefix("-D").and_then(|s| s.split_once('=')) {
                    if !k.is_empty() && !k.contains('$') && !v.contains('$') {
                        options.insert(format!("cmake.{k}"), v.to_owned());
                    }
                }
            }
        }
    }

    let push_q =
        |quarantine: &mut Vec<QuarantineEntry>, ver: Option<String>, cat: &str, reason: String| {
            quarantine.push(QuarantineEntry {
                ecosystem: Ecosystem::Xmake,
                upstream_name: pkg_name.to_owned(),
                version: ver,
                upstream_ref: rel_ref.to_owned(),
                category: cat.into(),
                reason,
            });
        };

    if has_custom_script {
        push_q(
            quarantine,
            None,
            "dynamic_recipe",
            "xmake.lua uses custom io.replace/os.cp/os.vrun/xmake script".into(),
        );
        return;
    }
    if has_patches {
        push_q(
            quarantine,
            None,
            "unsupported_patch",
            "xmake.lua declares remote/conditional add_patches()".into(),
        );
        return;
    }
    let Some(backend) = backend else {
        push_q(
            quarantine,
            None,
            "unsupported_backend",
            "xmake.lua has no static cmake/meson/autoconf tool call".into(),
        );
        return;
    };
    let Some(raw_lic) = raw_license else {
        push_q(
            quarantine,
            None,
            "missing_license",
            "xmake.lua missing set_license()".into(),
        );
        return;
    };
    let Some(license) = normalize_license(&raw_lic) else {
        push_q(
            quarantine,
            None,
            "invalid_license",
            format!("non-SPDX xmake license {raw_lic:?}"),
        );
        return;
    };
    if versions.is_empty() || url_templates.is_empty() {
        push_q(
            quarantine,
            None,
            "missing_source",
            "xmake.lua missing static add_urls() or add_versions()".into(),
        );
        return;
    }

    // Only keep static options matching the detected backend
    if backend != Backend::Cmake {
        options.clear();
    }

    for (raw_ver, sha256) in versions {
        let Some(version) = parse_semver(&raw_ver) else {
            push_q(
                quarantine,
                Some(raw_ver.clone()),
                "non_semver",
                format!("non-SemVer xmake version {raw_ver:?}"),
            );
            continue;
        };
        let url = url_templates.iter().find_map(|tmpl| {
            let expanded = expand_xmake_url(tmpl, &raw_ver)?;
            validate_https_url(&expanded).filter(|u| has_supported_archive_ext(u))
        });
        let Some(source_url) = url else {
            push_q(
                quarantine,
                Some(raw_ver),
                "unsupported_archive",
                "could not expand a supported static HTTPS source archive URL".into(),
            );
            continue;
        };
        candidates.push(RawCandidate {
            ecosystem: Ecosystem::Xmake,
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
            options: options.clone(),
            patches: Vec::new(),
            dependencies: deps.clone(),
            features: BTreeMap::new(),
            faithfulness: 65,
        });
    }
}

fn expand_xmake_url(template: &str, raw_ver: &str) -> Option<String> {
    let bare = raw_ver.strip_prefix('v').unwrap_or(raw_ver);
    let expanded = template
        .replace("$(version)", raw_ver)
        .replace("${version}", raw_ver);
    // Reject URLs that still contain Lua template expressions or unexpanded vars.
    if expanded.contains("$(") || expanded.contains("${") {
        // Handle simple `v$(version)` when raw_ver already starts with `v`
        let _ = bare;
        return None;
    }
    Some(expanded)
}

fn strip_lua_comment(line: &str) -> &str {
    let mut quote = None;
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if let Some(q) = quote {
            if bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            if bytes[i] == q {
                quote = None;
            }
        } else if bytes[i] == b'"' || bytes[i] == b'\'' {
            quote = Some(bytes[i]);
        } else if bytes[i] == b'-' && bytes.get(i + 1) == Some(&b'-') {
            return &line[..i];
        }
        i += 1;
    }
    line
}

fn call_single_str<'a>(line: &'a str, func: &str) -> Option<&'a str> {
    let args = call_str_args(line, func)?;
    (args.len() == 1).then(|| args[0])
}

fn call_str_args<'a>(line: &'a str, func: &str) -> Option<Vec<&'a str>> {
    let rest = line.strip_prefix(func)?.trim_start();
    let inner = rest.strip_prefix('(')?.strip_suffix(')')?;
    let mut out = Vec::new();
    for part in inner.split(',') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(lit) = lua_str_lit(trimmed) {
            out.push(lit);
        } else {
            // Stop at table options like `{version = function ...}`
            break;
        }
    }
    (!out.is_empty()).then_some(out)
}

fn lua_str_lit(s: &str) -> Option<&str> {
    let q = s.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let inner = s[1..].strip_suffix(q)?;
    if inner.contains(q) || inner.contains('\\') {
        return None;
    }
    Some(inner)
}
