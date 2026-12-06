//! Static vcpkg (`ports/<name>/`) importer. Never executes CMake.

use std::{collections::BTreeMap, fs, path::Path};

use dorn_core::{VersionReq, cfg::CfgExpr};
use dorn_index::Backend;
use serde::Deserialize;

use crate::{
    archive::has_supported_archive_ext,
    model::{
        Ecosystem, QuarantineEntry, RawCandidate, RawDependency, RawPatch, is_hex,
        normalize_homepage, parse_semver, validate_https_url,
    },
    patch::normalize_unified_patch,
    spdx_norm::normalize_license,
};

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct VcpkgJson {
    name: String,
    version: Option<String>,
    version_semver: Option<String>,
    version_string: Option<String>,
    version_date: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    port_version: u32,
    license: Option<String>,
    homepage: Option<String>,
    #[serde(default)]
    dependencies: Vec<VcpkgDep>,
    #[serde(default)]
    default_features: Vec<VcpkgDefaultFeature>,
    #[serde(default)]
    features: BTreeMap<String, VcpkgFeature>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum VcpkgDefaultFeature {
    Name(String),
    Detailed { name: String },
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct VcpkgFeature {
    #[serde(default)]
    dependencies: Vec<VcpkgDep>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum VcpkgDep {
    Name(String),
    Detailed(VcpkgDepDetail),
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct VcpkgDepDetail {
    name: String,
    #[serde(rename = "version>=")]
    version: Option<String>,
    #[serde(default)]
    features: Vec<String>,
    default_features: Option<bool>,
    platform: Option<String>,
    #[serde(default)]
    host: bool,
}

/// Scan a `microsoft/vcpkg` checkout (`<root>/ports/<name>/...`).
pub fn scan_vcpkg(
    root: &Path,
    upstream_url: &str,
    upstream_revision: &str,
    candidates: &mut Vec<RawCandidate>,
    quarantine: &mut Vec<QuarantineEntry>,
) -> Result<(), String> {
    let ports_dir = root.join("ports");
    if !ports_dir.is_dir() {
        return Err(format!("missing ports/ directory in {}", root.display()));
    }
    let mut ports: Vec<_> = fs::read_dir(&ports_dir)
        .map_err(|e| format!("read {}: {e}", ports_dir.display()))?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .collect();
    ports.sort_by_key(|e| e.file_name());

    for entry in ports {
        let port = entry.file_name().to_string_lossy().into_owned();
        let dir = entry.path();
        let manifest_path = dir.join("vcpkg.json");
        let portfile_path = dir.join("portfile.cmake");
        if !manifest_path.is_file() || !portfile_path.is_file() {
            continue;
        }
        match convert_port(&port, &dir, upstream_url, upstream_revision) {
            Ok(candidate) => candidates.push(candidate),
            Err((version, category, reason)) => quarantine.push(QuarantineEntry {
                ecosystem: Ecosystem::Vcpkg,
                upstream_name: port.clone(),
                version,
                upstream_ref: format!("ports/{port}/portfile.cmake"),
                category,
                reason,
            }),
        }
    }
    Ok(())
}

fn convert_port(
    port: &str,
    dir: &Path,
    upstream_url: &str,
    upstream_revision: &str,
) -> Result<RawCandidate, (Option<String>, String, String)> {
    let manifest_text = fs::read_to_string(dir.join("vcpkg.json"))
        .map_err(|e| (None, "parse_error".into(), format!("read vcpkg.json: {e}")))?;
    let portfile_text = fs::read_to_string(dir.join("portfile.cmake")).map_err(|e| {
        (
            None,
            "parse_error".into(),
            format!("read portfile.cmake: {e}"),
        )
    })?;
    let meta: VcpkgJson = serde_json::from_str(&manifest_text)
        .map_err(|e| (None, "parse_error".into(), format!("parse vcpkg.json: {e}")))?;

    if meta.name != port {
        return Err((
            None,
            "name_mismatch".into(),
            format!("vcpkg.json name {:?} != dir {port:?}", meta.name),
        ));
    }

    let raw_version = meta
        .version_semver
        .as_deref()
        .or(meta.version.as_deref())
        .or(meta.version_string.as_deref())
        .or(meta.version_date.as_deref())
        .ok_or_else(|| {
            (
                None,
                "missing_version".into(),
                "missing version in vcpkg.json".into(),
            )
        })?;

    let version = parse_semver(raw_version).ok_or_else(|| {
        (
            Some(raw_version.to_owned()),
            "non_semver".into(),
            format!("non-SemVer vcpkg version {raw_version:?}"),
        )
    })?;

    let raw_license = meta.license.as_deref().ok_or_else(|| {
        (
            Some(raw_version.to_owned()),
            "missing_license".into(),
            "missing license in vcpkg.json".into(),
        )
    })?;
    let license = normalize_license(raw_license).ok_or_else(|| {
        (
            Some(raw_version.to_owned()),
            "invalid_license".into(),
            format!("non-SPDX vcpkg license {raw_license:?}"),
        )
    })?;
    let homepage = meta.homepage.as_deref().and_then(normalize_homepage);

    let cmds = parse_cmake_commands(&portfile_text);
    let mut source_url: Option<String> = None;
    let mut sha512: Option<String> = None;
    let mut backend: Option<Backend> = None;
    let mut options: BTreeMap<String, String> = BTreeMap::new();
    let mut patch_names: Vec<String> = Vec::new();
    let mut source_var: Option<String> = None;
    let mut static_vars: BTreeMap<String, String> = BTreeMap::new();
    let mut feature_opt_vars: Vec<String> = Vec::new();
    let default_feature_set: std::collections::BTreeSet<String> = meta
        .default_features
        .iter()
        .map(|df| match df {
            VcpkgDefaultFeature::Name(n) | VcpkgDefaultFeature::Detailed { name: n } => n.clone(),
        })
        .collect();

    let mut idx = 0;
    while idx < cmds.len() {
        let (cmd, args) = &cmds[idx];
        let lower = cmd.to_ascii_lowercase();
        match lower.as_str() {
            "if" => {
                // 1) Handle static default-var idiom: `if(NOT DEFINED VAR) set(VAR VAL) endif()`.
                if args.len() == 3
                    && args[0] == "NOT"
                    && args[1] == "DEFINED"
                    && !args[2].contains('$')
                    && idx + 2 < cmds.len()
                    && cmds[idx + 1].0.eq_ignore_ascii_case("set")
                    && cmds[idx + 1].1.len() == 2
                    && cmds[idx + 1].1[0] == args[2]
                    && !cmds[idx + 1].1[1].contains('$')
                    && cmds[idx + 2].0.eq_ignore_ascii_case("endif")
                {
                    static_vars
                        .entry(args[2].clone())
                        .or_insert_with(|| cmds[idx + 1].1[1].clone());
                    idx += 3;
                    continue;
                }
                // 2) Handle MSVC CRT linkage static/dynamic branch: default to dynamic CRT (`else` value).
                if args.len() == 3
                    && args[0] == "VCPKG_CRT_LINKAGE"
                    && args[1] == "STREQUAL"
                    && args[2] == "static"
                    && idx + 4 < cmds.len()
                    && cmds[idx + 1].0.eq_ignore_ascii_case("set")
                    && cmds[idx + 1].1.len() == 2
                    && cmds[idx + 2].0.eq_ignore_ascii_case("else")
                    && cmds[idx + 3].0.eq_ignore_ascii_case("set")
                    && cmds[idx + 3].1.len() == 2
                    && cmds[idx + 3].1[0] == cmds[idx + 1].1[0]
                    && !cmds[idx + 3].1[1].contains('$')
                    && cmds[idx + 4].0.eq_ignore_ascii_case("endif")
                {
                    static_vars.insert(cmds[idx + 3].1[0].clone(), cmds[idx + 3].1[1].clone());
                    idx += 5;
                    continue;
                }
                // 3) Allow simple `if (...) ... endif()` blocks that contain ONLY harmless vcpkg
                // post-install housekeeping commands (e.g. `vcpkg_copy_pdbs()`, `file(REMOVE_RECURSE ...)`).
                let mut end = idx + 1;
                let mut depth = 1usize;
                let mut safe = true;
                while end < cmds.len() && depth > 0 {
                    let inner_cmd = cmds[end].0.to_ascii_lowercase();
                    let inner_args = &cmds[end].1;
                    match inner_cmd.as_str() {
                        "if" => {
                            depth += 1;
                            safe = false;
                        }
                        "endif" => depth -= 1,
                        "else" | "elseif" => safe = false,
                        "vcpkg_copy_pdbs"
                        | "vcpkg_fixup_pkgconfig"
                        | "vcpkg_cmake_config_fixup"
                        | "vcpkg_copy_tools"
                        | "vcpkg_clean_executables_in_bin"
                        | "vcpkg_install_copyright"
                        | "vcpkg_check_linkage" => {}
                        "file"
                            if inner_args.first().is_some_and(|op| {
                                matches!(op.as_str(), "REMOVE" | "REMOVE_RECURSE" | "INSTALL")
                                    || (op == "RENAME"
                                        && inner_args.len() == 3
                                        && inner_args[1].starts_with("${CURRENT_PACKAGES_DIR}/")
                                        && inner_args[2].starts_with("${CURRENT_PACKAGES_DIR}/"))
                            }) => {}
                        _ => safe = false,
                    }
                    end += 1;
                }
                if !safe || depth != 0 {
                    return Err((
                        Some(raw_version.to_owned()),
                        "dynamic_portfile".into(),
                        "portfile uses dynamic control flow `if`".into(),
                    ));
                }
                idx = end;
                continue;
            }
            "foreach" | "while" | "function" | "macro" => {
                return Err((
                    Some(raw_version.to_owned()),
                    "dynamic_portfile".into(),
                    format!("portfile uses dynamic control flow `{lower}`"),
                ));
            }
            "endif" | "endforeach" | "endwhile" | "endfunction" | "endmacro" => {}
            "set" => {
                if args.len() == 2 && !args[0].contains('$') && !args[1].contains('$') {
                    static_vars.insert(args[0].clone(), args[1].clone());
                } else if args.first().is_some_and(|k| k.starts_with("VCPKG_")) {
                    // Harmless vcpkg policy/linkage/build-type metadata
                } else {
                    return Err((
                        Some(raw_version.to_owned()),
                        "dynamic_portfile".into(),
                        format!("portfile uses dynamic set({:?})", args.first()),
                    ));
                }
            }
            "vcpkg_check_features" => {
                if let Some(var_name) = arg_after(args, "OUT_FEATURE_OPTIONS") {
                    feature_opt_vars.push(format!("${{{var_name}}}"));
                }
                parse_vcpkg_check_features(args, &default_feature_set, &mut options);
            }
            "vcpkg_extract_source_archive" => {
                if let Some(out_var) = args.first().filter(|a| !a.starts_with("ARCHIVE")) {
                    source_var = Some(format!("${{{out_var}}}"));
                }
                collect_patches(args, &mut patch_names);
            }
            "vcpkg_from_github" => {
                let sub = |s: &str| {
                    let mut out = s
                        .replace("${VERSION}", raw_version)
                        .replace("${PORT}", port);
                    for (k, v) in &static_vars {
                        out = out.replace(&format!("${{{k}}}"), v);
                    }
                    out
                };
                let repo = arg_after(args, "REPO").map(sub);
                let ref_val = arg_after(args, "REF").map(sub);
                let sum = arg_after(args, "SHA512").filter(|s| is_hex(s, 128));
                let Some((repo, ref_val, sum)) =
                    repo.zip(ref_val).zip(sum).map(|((r, rf), s)| (r, rf, s))
                else {
                    return Err((
                        Some(raw_version.to_owned()),
                        "dynamic_source".into(),
                        "vcpkg_from_github missing static REPO/REF/SHA512".into(),
                    ));
                };
                if repo.contains('$') || ref_val.contains('$') {
                    return Err((
                        Some(raw_version.to_owned()),
                        "dynamic_source".into(),
                        "vcpkg_from_github uses dynamic variable expansion".into(),
                    ));
                }
                if source_url.is_some() {
                    return Err((
                        Some(raw_version.to_owned()),
                        "multiple_sources".into(),
                        "portfile declares multiple sources".into(),
                    ));
                }
                let url = format!("https://github.com/{repo}/archive/{ref_val}.tar.gz");
                source_url = validate_https_url(&url);
                sha512 = Some(sum.to_ascii_lowercase());
                source_var = arg_after(args, "OUT_SOURCE_PATH").map(|v| format!("${{{v}}}"));
                collect_patches(args, &mut patch_names);
            }
            "vcpkg_from_gitlab" => {
                let sub = |s: &str| {
                    s.replace("${VERSION}", raw_version)
                        .replace("${PORT}", port)
                };
                let gitlab_url = arg_after(args, "GITLAB_URL").map(sub);
                let repo = arg_after(args, "REPO").map(sub);
                let ref_val = arg_after(args, "REF").map(sub);
                let sum = arg_after(args, "SHA512").filter(|s| is_hex(s, 128));
                let Some(((gurl, repo), (ref_val, sum))) =
                    gitlab_url.zip(repo).zip(ref_val.zip(sum))
                else {
                    return Err((
                        Some(raw_version.to_owned()),
                        "dynamic_source".into(),
                        "vcpkg_from_gitlab missing static GITLAB_URL/REPO/REF/SHA512".into(),
                    ));
                };
                if gurl.contains('$') || repo.contains('$') || ref_val.contains('$') {
                    return Err((
                        Some(raw_version.to_owned()),
                        "dynamic_source".into(),
                        "vcpkg_from_gitlab uses dynamic variable expansion".into(),
                    ));
                }
                let base = gurl.trim_end_matches('/');
                let repo_name = repo.rsplit('/').next().unwrap_or(&repo);
                let url = format!("{base}/{repo}/-/archive/{ref_val}/{repo_name}-{ref_val}.tar.gz");
                source_url = validate_https_url(&url);
                sha512 = Some(sum.to_ascii_lowercase());
                source_var = arg_after(args, "OUT_SOURCE_PATH").map(|v| format!("${{{v}}}"));
                collect_patches(args, &mut patch_names);
            }
            "vcpkg_from_sourceforge" => {
                let sub = |s: &str| {
                    let mut out = s
                        .replace("${VERSION}", raw_version)
                        .replace("${PORT}", port);
                    for (k, v) in &static_vars {
                        out = out.replace(&format!("${{{k}}}"), v);
                    }
                    out
                };
                let project = arg_after(args, "PROJECT").map(sub);
                let filename = arg_after(args, "FILENAME").map(sub);
                let sum = arg_after(args, "SHA512").filter(|s| is_hex(s, 128));
                let Some(((project, filename), sum)) = project.zip(filename).zip(sum) else {
                    return Err((
                        Some(raw_version.to_owned()),
                        "dynamic_source".into(),
                        "vcpkg_from_sourceforge missing static PROJECT/FILENAME/SHA512".into(),
                    ));
                };
                let repo = arg_after(args, "REPO").map(sub);
                let ref_val = arg_after(args, "REF").map(sub);
                if project.contains('$')
                    || filename.contains('$')
                    || repo.as_deref().is_some_and(|s| s.contains('$'))
                    || ref_val.as_deref().is_some_and(|s| s.contains('$'))
                {
                    return Err((
                        Some(raw_version.to_owned()),
                        "dynamic_source".into(),
                        "vcpkg_from_sourceforge uses dynamic variable expansion".into(),
                    ));
                }
                let mut path = format!("https://downloads.sourceforge.net/project/{project}");
                if let Some(r) = repo.filter(|s| !s.is_empty()) {
                    path.push('/');
                    path.push_str(r.trim_matches('/'));
                }
                if let Some(rf) = ref_val.filter(|s| !s.is_empty()) {
                    path.push('/');
                    path.push_str(rf.trim_matches('/'));
                }
                path.push('/');
                path.push_str(filename.trim_start_matches('/'));
                source_url = validate_https_url(&path);
                sha512 = Some(sum.to_ascii_lowercase());
                source_var = arg_after(args, "OUT_SOURCE_PATH").map(|v| format!("${{{v}}}"));
                collect_patches(args, &mut patch_names);
            }
            "vcpkg_download_distfile" => {
                let sub = |s: &str| {
                    s.replace("${VERSION}", raw_version)
                        .replace("${PORT}", port)
                };
                let url = arg_after(args, "URLS").map(sub);
                let sum = arg_after(args, "SHA512").filter(|s| is_hex(s, 128));
                if let Some((u, s)) = url.zip(sum) {
                    if !u.contains('$')
                        && validate_https_url(&u).is_some()
                        && has_supported_archive_ext(&u)
                        && source_url.is_none()
                    {
                        source_url = Some(u);
                        sha512 = Some(s.to_ascii_lowercase());
                    }
                }
            }
            "vcpkg_cmake_configure" => {
                if backend.is_some() {
                    return Err((
                        Some(raw_version.to_owned()),
                        "multiple_backends".into(),
                        "portfile configures multiple build backends".into(),
                    ));
                }
                if let Some(sp) = arg_after(args, "SOURCE_PATH") {
                    if source_var.as_deref().is_some_and(|sv| sp != sv) {
                        return Err((
                            Some(raw_version.to_owned()),
                            "custom_source_path".into(),
                            format!("vcpkg_cmake_configure uses non-root SOURCE_PATH {sp:?}"),
                        ));
                    }
                }
                if has_nontrivial_profile_options(args) {
                    return Err((
                        Some(raw_version.to_owned()),
                        "profile_options".into(),
                        "portfile uses profile-specific OPTIONS_DEBUG/OPTIONS_RELEASE".into(),
                    ));
                }
                backend = Some(Backend::Cmake);
                extract_cmake_options(args, "cmake", &feature_opt_vars, &static_vars, &mut options)
                    .map_err(|r| (Some(raw_version.to_owned()), "dynamic_options".into(), r))?;
            }
            "vcpkg_configure_meson" => {
                if backend.is_some() {
                    return Err((
                        Some(raw_version.to_owned()),
                        "multiple_backends".into(),
                        "portfile configures multiple build backends".into(),
                    ));
                }
                backend = Some(Backend::Meson);
                extract_cmake_options(args, "meson", &feature_opt_vars, &static_vars, &mut options)
                    .map_err(|r| (Some(raw_version.to_owned()), "dynamic_options".into(), r))?;
            }
            "vcpkg_configure_make" => {
                if backend.is_some() {
                    return Err((
                        Some(raw_version.to_owned()),
                        "multiple_backends".into(),
                        "portfile configures multiple build backends".into(),
                    ));
                }
                backend = Some(Backend::Autotools);
            }
            // Harmless standard vcpkg housekeeping commands.
            "vcpkg_cmake_install"
            | "vcpkg_cmake_config_fixup"
            | "vcpkg_install_meson"
            | "vcpkg_install_make"
            | "vcpkg_fixup_pkgconfig"
            | "vcpkg_install_copyright"
            | "vcpkg_copy_pdbs"
            | "vcpkg_check_linkage"
            | "vcpkg_clean_executables_in_bin"
            | "vcpkg_copy_tools"
            | "vcpkg_buildpath_length_warning" => {}
            "vcpkg_replace_string" => {
                // Allow only harmless post-install `.natvis` path fixups under `${CURRENT_PACKAGES_DIR}/`;
                // quarantine source mutations and CMake config edits (e.g. `find_dependency`).
                let is_harmless_natvis = args
                    .first()
                    .is_some_and(|p| p.starts_with("${CURRENT_PACKAGES_DIR}/"))
                    && args.iter().skip(1).any(|a| a.contains(".natvis"));
                if !is_harmless_natvis {
                    return Err((
                        Some(raw_version.to_owned()),
                        "dynamic_portfile".into(),
                        "portfile mutates files via vcpkg_replace_string".into(),
                    ));
                }
            }
            "file" => {
                // Reject `file(WRITE ...)` / `file(APPEND ...)` / `file(COPY ...)` that synthesize build inputs,
                // allowing only post-install removal, install, or copying vcpkg's `usage` doc.
                let allowed_file = args.first().is_some_and(|op| {
                    matches!(op.as_str(), "REMOVE" | "REMOVE_RECURSE" | "INSTALL")
                        || (op == "COPY"
                            && args.get(1).is_some_and(|src| {
                                src.ends_with("/usage") || src == "${CMAKE_CURRENT_LIST_DIR}/usage"
                            }))
                });
                if !allowed_file {
                    return Err((
                        Some(raw_version.to_owned()),
                        "dynamic_portfile".into(),
                        format!("portfile uses untranslated file({:?})", args.first()),
                    ));
                }
            }
            other => {
                return Err((
                    Some(raw_version.to_owned()),
                    "dynamic_portfile".into(),
                    format!("portfile uses untranslated command `{other}`"),
                ));
            }
        }
        idx += 1;
    }

    let source_url = source_url.ok_or_else(|| {
        (
            Some(raw_version.to_owned()),
            "missing_source".into(),
            "no static HTTPS archive source in portfile.cmake".into(),
        )
    })?;
    if !has_supported_archive_ext(&source_url) {
        return Err((
            Some(raw_version.to_owned()),
            "unsupported_archive".into(),
            format!("unsupported archive URL {source_url}"),
        ));
    }
    let backend = backend.ok_or_else(|| {
        (
            Some(raw_version.to_owned()),
            "unsupported_backend".into(),
            "no static CMake/Meson/Autotools configure in portfile.cmake".into(),
        )
    })?;

    // Load and validate local patch files.
    let mut patches = Vec::new();
    for pname in patch_names {
        if pname.contains('$') {
            return Err((
                Some(raw_version.to_owned()),
                "unsupported_patch".into(),
                format!("dynamic patch path {pname:?}"),
            ));
        }
        let ppath = dir.join(&pname);
        let raw_bytes = fs::read(&ppath).map_err(|e| {
            (
                Some(raw_version.to_owned()),
                "unsupported_patch".into(),
                format!("missing patch file {pname}: {e}"),
            )
        })?;
        let bytes = normalize_unified_patch(&raw_bytes).map_err(|r| {
            (
                Some(raw_version.to_owned()),
                "unsupported_patch".into(),
                format!("patch {pname}: {r}"),
            )
        })?;
        patches.push(RawPatch { name: pname, bytes });
    }

    // Parse base dependencies and feature dependencies.
    let mut dependencies = Vec::new();
    for dep in meta.dependencies {
        if let Some(d) = parse_vcpkg_dep(dep, false)
            .map_err(|r| (Some(raw_version.to_owned()), "invalid_dependency".into(), r))?
        {
            if !dependencies
                .iter()
                .any(|x: &RawDependency| x.upstream_name == d.upstream_name && x.cfg == d.cfg)
            {
                dependencies.push(d);
            }
        }
    }

    let mut features: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (fname, fdef) in meta.features {
        if !is_feature_name(&fname) {
            continue;
        }
        let mut enables = Vec::new();
        for dep in fdef.dependencies {
            if let Some(d) = parse_vcpkg_dep(dep, true)
                .map_err(|r| (Some(raw_version.to_owned()), "invalid_dependency".into(), r))?
            {
                // Skip self-feature references in vcpkg (e.g. feature depending on same port).
                if d.upstream_name == port {
                    for subf in d.features {
                        if subf != fname && is_feature_name(&subf) {
                            enables.push(subf);
                        }
                    }
                    continue;
                }
                enables.push(format!("dep:{}", d.upstream_name));
                if !dependencies
                    .iter()
                    .any(|x| x.upstream_name == d.upstream_name && x.cfg == d.cfg)
                {
                    dependencies.push(d);
                }
            }
        }
        enables.sort();
        enables.dedup();
        features.insert(fname, enables);
    }

    if !meta.default_features.is_empty() {
        let mut defaults = Vec::new();
        for df in meta.default_features {
            let name = match df {
                VcpkgDefaultFeature::Name(n) => n,
                VcpkgDefaultFeature::Detailed { name } => name,
            };
            if features.contains_key(&name) {
                defaults.push(name);
            }
        }
        defaults.sort();
        defaults.dedup();
        if !defaults.is_empty() {
            features.insert("default".into(), defaults);
        }
    }

    let faithfulness =
        85 + if !options.is_empty() { 5 } else { 0 } + if !features.is_empty() { 5 } else { 0 };

    Ok(RawCandidate {
        ecosystem: Ecosystem::Vcpkg,
        upstream_name: port.to_owned(),
        upstream_url: upstream_url.to_owned(),
        upstream_ref: format!("ports/{port}/portfile.cmake"),
        upstream_revision: upstream_revision.to_owned(),
        version,
        license,
        homepage,
        repo_url: None,
        repology_project: None,
        language: None,
        source_url,
        sha256: None,
        sha512,
        sha1: None,
        allow_unpinned: false,
        backend,
        detect_backend: false,
        options,
        patches,
        dependencies,
        features,
        faithfulness,
    })
}

fn parse_vcpkg_dep(dep: VcpkgDep, optional: bool) -> Result<Option<RawDependency>, String> {
    let detail = match dep {
        VcpkgDep::Name(name) => VcpkgDepDetail {
            name,
            version: None,
            features: Vec::new(),
            default_features: None,
            platform: None,
            host: false,
        },
        VcpkgDep::Detailed(d) => d,
    };
    // Skip vcpkg-internal build helper ports (vcpkg-cmake, vcpkg-cmake-config, etc.).
    if detail.host || detail.name.starts_with("vcpkg-") {
        return Ok(None);
    }
    let req = match detail.version {
        Some(v) => {
            let base = v.split('#').next().unwrap_or(&v);
            let parsed =
                parse_semver(base).ok_or_else(|| format!("non-SemVer vcpkg dep version {v:?}"))?;
            format!(">={parsed}")
                .parse::<VersionReq>()
                .map_err(|e| format!("invalid dep version req: {e}"))?
        }
        None => VersionReq::STAR,
    };
    let cfg = match detail.platform {
        Some(p) => Some(
            translate_vcpkg_platform(&p)
                .ok_or_else(|| format!("untranslatable vcpkg platform expr {p:?}"))?,
        ),
        None => None,
    };
    let mut features = detail.features;
    let has_core = features.iter().any(|f| f == "core");
    features.retain(|f| f != "core" && is_feature_name(f));
    features.sort();
    features.dedup();
    Ok(Some(RawDependency {
        upstream_name: detail.name,
        req,
        cfg,
        features,
        optional,
        default_features: !has_core && detail.default_features.unwrap_or(true),
    }))
}

fn is_feature_name(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn arg_after<'a>(args: &'a [String], key: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| a == key)
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
}

fn collect_patches(args: &[String], out: &mut Vec<String>) {
    let Some(start) = args.iter().position(|a| a == "PATCHES") else {
        return;
    };
    let keywords = [
        "OUT_SOURCE_PATH",
        "REPO",
        "REF",
        "SHA512",
        "HEAD_REF",
        "GITLAB_URL",
        "FILENAME",
    ];
    for arg in &args[start + 1..] {
        if keywords.contains(&arg.as_str()) {
            break;
        }
        out.push(arg.clone());
    }
}

fn parse_vcpkg_check_features(
    args: &[String],
    default_features: &std::collections::BTreeSet<String>,
    out: &mut BTreeMap<String, String>,
) {
    let mut i = 0;
    let mut mode: Option<bool> = None; // Some(false) = FEATURES, Some(true) = INVERTED_FEATURES
    while i < args.len() {
        match args[i].as_str() {
            "OUT_FEATURE_OPTIONS" => {
                i += 2;
                mode = None;
            }
            "FEATURES" => {
                mode = Some(false);
                i += 1;
            }
            "INVERTED_FEATURES" => {
                mode = Some(true);
                i += 1;
            }
            _ => {
                if let Some(inverted) = mode {
                    if i + 1 < args.len() {
                        let feat = &args[i];
                        let opt = &args[i + 1];
                        let enabled = default_features.contains(feat);
                        let val = if enabled ^ inverted { "ON" } else { "OFF" };
                        if !opt.is_empty() && !opt.chars().any(char::is_control) {
                            out.insert(format!("cmake.{opt}"), val.to_owned());
                        }
                        i += 2;
                        continue;
                    }
                }
                i += 1;
            }
        }
    }
}

fn has_nontrivial_profile_options(args: &[String]) -> bool {
    let stop = [
        "OPTIONS",
        "MAYBE_UNUSED_VARIABLES",
        "SOURCE_PATH",
        "GENERATOR",
        "WINDOWS_USE_MSBUILD",
        "DISABLE_PARALLEL_CONFIGURE",
    ];
    let mut in_profile = false;
    for a in args {
        if matches!(a.as_str(), "OPTIONS_DEBUG" | "OPTIONS_RELEASE") {
            in_profile = true;
            continue;
        }
        if stop.contains(&a.as_str()) {
            in_profile = false;
            continue;
        }
        if in_profile {
            let is_install_layout_override = a
                .strip_prefix("-D")
                .and_then(|rest| rest.split_once('='))
                .is_some_and(|(k, v)| {
                    v.contains("${CURRENT_PACKAGES_DIR}")
                        && (k.ends_with("INSTALL_DIR")
                            || k.ends_with("DATADIR")
                            || k.ends_with("DATAROOTDIR")
                            || k.ends_with("INCLUDEDIR")
                            || k.ends_with("LIBDIR")
                            || k.ends_with("BINDIR")
                            || k.ends_with("PKGCONFIG_DIR"))
                });
            if !is_install_layout_override {
                return true;
            }
        }
    }
    false
}

fn extract_cmake_options(
    args: &[String],
    prefix: &str,
    feature_opt_vars: &[String],
    static_vars: &BTreeMap<String, String>,
    out: &mut BTreeMap<String, String>,
) -> Result<(), String> {
    let Some(start) = args.iter().position(|a| a == "OPTIONS") else {
        return Ok(());
    };
    let stop = [
        "OPTIONS_DEBUG",
        "OPTIONS_RELEASE",
        "MAYBE_UNUSED_VARIABLES",
        "SOURCE_PATH",
        "GENERATOR",
    ];
    for opt in &args[start + 1..] {
        if stop.contains(&opt.as_str()) {
            break;
        }
        if feature_opt_vars.iter().any(|v| v == opt) {
            continue;
        }
        let mut expanded = opt.clone();
        for (k, v) in static_vars {
            expanded = expanded.replace(&format!("${{{k}}}"), v);
        }
        if expanded.contains('$') {
            return Err(format!("dynamic option {opt:?}"));
        }
        if let Some((k, v)) = expanded.strip_prefix("-D").and_then(|s| s.split_once('=')) {
            if !k.is_empty() && !k.chars().any(char::is_control) && !v.contains('\0') {
                out.insert(format!("{prefix}.{k}"), v.to_owned());
                continue;
            }
        }
        return Err(format!("untranslated {prefix} option {opt:?}"));
    }
    Ok(())
}

/// Minimal CMake command tokenizer (handles comments, double-quoted strings, and multiline calls).
fn parse_cmake_commands(text: &str) -> Vec<(String, Vec<String>)> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // Skip whitespace and comments
        while i < bytes.len() {
            if bytes[i].is_ascii_whitespace() {
                i += 1;
            } else if bytes[i] == b'#' {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            } else {
                break;
            }
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
            i += 1;
        }
        let name = text[start..i].to_owned();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'(' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        i += 1; // skip '('
        let mut args = Vec::new();
        let mut paren_depth = 1usize;
        while i < bytes.len() && paren_depth > 0 {
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= bytes.len() {
                break;
            }
            if bytes[i] == b'#' {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            if bytes[i] == b')' {
                paren_depth -= 1;
                i += 1;
                continue;
            }
            if bytes[i] == b'(' {
                paren_depth += 1;
                i += 1;
                continue;
            }
            if bytes[i] == b'"' {
                i += 1;
                let mut val = String::new();
                while i < bytes.len() && bytes[i] != b'"' {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        i += 1;
                    }
                    val.push(bytes[i] as char);
                    i += 1;
                }
                if i < bytes.len() {
                    i += 1;
                }
                args.push(val);
            } else {
                let tok_start = i;
                while i < bytes.len()
                    && !bytes[i].is_ascii_whitespace()
                    && bytes[i] != b')'
                    && bytes[i] != b'('
                    && bytes[i] != b'#'
                {
                    i += 1;
                }
                if i > tok_start {
                    args.push(text[tok_start..i].to_owned());
                }
            }
        }
        if !name.is_empty() {
            out.push((name, args));
        }
    }
    out
}

fn translate_vcpkg_platform(input: &str) -> Option<CfgExpr> {
    fn eat(input: &mut &str, token: char) -> bool {
        *input = input.trim_start();
        if let Some(rest) = input.strip_prefix(token) {
            *input = rest;
            true
        } else {
            false
        }
    }
    fn atom(input: &mut &str, depth: u16) -> Option<String> {
        if depth > 32 {
            return None;
        }
        if eat(input, '!') {
            return Some(format!("not({})", atom(input, depth + 1)?));
        }
        if eat(input, '(') {
            let res = group(input, '|', depth + 1)?;
            return eat(input, ')').then_some(res);
        }
        let end = input
            .find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(input.len());
        let (name, rest) = input.split_at(end);
        *input = rest;
        Some(match name {
            "windows" | "linux" => format!("target_os = {name:?}"),
            "osx" => r#"target_os = "macos""#.into(),
            "x64" => r#"target_arch = "x86_64""#.into(),
            "arm64" => r#"target_arch = "aarch64""#.into(),
            _ => return None,
        })
    }
    fn group(input: &mut &str, op: char, depth: u16) -> Option<String> {
        let mut parts = Vec::new();
        loop {
            parts.push(if op == '|' {
                group(input, '&', depth)?
            } else {
                atom(input, depth)?
            });
            if !eat(input, op) {
                break;
            }
        }
        if parts.len() == 1 {
            parts.pop()
        } else {
            Some(format!(
                "{}({})",
                if op == '|' { "any" } else { "all" },
                parts.join(", ")
            ))
        }
    }
    let mut rest = input;
    let expr = format!("cfg({})", group(&mut rest, '|', 0)?);
    if !rest.trim().is_empty() {
        return None;
    }
    expr.parse().ok()
}
