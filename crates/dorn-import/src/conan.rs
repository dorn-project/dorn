//! Static ConanCenter (`conan-center-index`) importer. Never executes Python.

use std::{collections::BTreeMap, fs, path::Path};

use dorn_core::VersionReq;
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
struct ConfigYml {
    versions: BTreeMap<String, FolderEntry>,
}

#[derive(Deserialize)]
struct FolderEntry {
    folder: String,
}

#[derive(Deserialize)]
struct ConanData {
    #[serde(default)]
    sources: BTreeMap<String, ConanSource>,
    #[serde(default)]
    patches: BTreeMap<String, Vec<ConanPatch>>,
}

#[derive(Deserialize)]
struct ConanSource {
    url: ConanUrls,
    sha256: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ConanUrls {
    Single(String),
    Mirrors(Vec<String>),
}

#[derive(Deserialize)]
struct ConanPatch {
    patch_file: Option<String>,
    #[serde(default)]
    patch_type: Option<String>,
    #[serde(default)]
    base_path: Option<String>,
}

/// Scan a `conan-center-index` checkout (`<root>/recipes/<port>/...`).
pub fn scan_conan_center(
    root: &Path,
    upstream_url: &str,
    upstream_revision: &str,
    candidates: &mut Vec<RawCandidate>,
    quarantine: &mut Vec<QuarantineEntry>,
) -> Result<(), String> {
    let recipes_dir = root.join("recipes");
    if !recipes_dir.is_dir() {
        return Err(format!("missing recipes/ directory in {}", root.display()));
    }
    let mut ports: Vec<_> = fs::read_dir(&recipes_dir)
        .map_err(|e| format!("read {}: {e}", recipes_dir.display()))?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .collect();
    ports.sort_by_key(|e| e.file_name());

    for entry in ports {
        let port = entry.file_name().to_string_lossy().into_owned();
        let port_dir = entry.path();
        let config_path = port_dir.join("config.yml");
        if !config_path.is_file() {
            continue;
        }
        let config_text = match fs::read_to_string(&config_path) {
            Ok(t) => t,
            Err(e) => {
                quarantine.push(QuarantineEntry {
                    ecosystem: Ecosystem::Conan,
                    upstream_name: port,
                    version: None,
                    upstream_ref: format!(
                        "recipes/{}/config.yml",
                        entry.file_name().to_string_lossy()
                    ),
                    category: "parse_error".into(),
                    reason: format!("read config.yml: {e}"),
                });
                continue;
            }
        };
        let config: ConfigYml = match serde_yaml_ng::from_str(&config_text) {
            Ok(c) => c,
            Err(e) => {
                quarantine.push(QuarantineEntry {
                    ecosystem: Ecosystem::Conan,
                    upstream_name: port.clone(),
                    version: None,
                    upstream_ref: format!("recipes/{port}/config.yml"),
                    category: "parse_error".into(),
                    reason: format!("parse config.yml: {e}"),
                });
                continue;
            }
        };

        let mut folder_cache: BTreeMap<String, Result<ParsedFolder, (String, String)>> =
            BTreeMap::new();

        for (raw_version, FolderEntry { folder }) in config.versions {
            let rel_folder = format!("recipes/{port}/{folder}");
            let parsed_folder = folder_cache
                .entry(folder.clone())
                .or_insert_with(|| parse_folder(&port, &port_dir.join(&folder)));

            let folder_data = match parsed_folder {
                Ok(data) => data,
                Err((cat, reason)) => {
                    quarantine.push(QuarantineEntry {
                        ecosystem: Ecosystem::Conan,
                        upstream_name: port.clone(),
                        version: Some(raw_version),
                        upstream_ref: format!("{rel_folder}/conanfile.py"),
                        category: cat.clone(),
                        reason: reason.clone(),
                    });
                    continue;
                }
            };

            let Some(version) = parse_semver(&raw_version) else {
                quarantine.push(QuarantineEntry {
                    ecosystem: Ecosystem::Conan,
                    upstream_name: port.clone(),
                    version: Some(raw_version.clone()),
                    upstream_ref: format!("{rel_folder}/conandata.yml"),
                    category: "non_semver".into(),
                    reason: format!("non-SemVer Conan version {raw_version:?}"),
                });
                continue;
            };

            let Some(source) = folder_data.data.sources.get(&raw_version) else {
                quarantine.push(QuarantineEntry {
                    ecosystem: Ecosystem::Conan,
                    upstream_name: port.clone(),
                    version: Some(raw_version),
                    upstream_ref: format!("{rel_folder}/conandata.yml"),
                    category: "missing_source".into(),
                    reason: "version absent from conandata.yml sources".into(),
                });
                continue;
            };

            let url = match pick_https_archive_url(&source.url) {
                Some(u) => u,
                None => {
                    quarantine.push(QuarantineEntry {
                        ecosystem: Ecosystem::Conan,
                        upstream_name: port.clone(),
                        version: Some(raw_version),
                        upstream_ref: format!("{rel_folder}/conandata.yml"),
                        category: "unsupported_archive".into(),
                        reason: "no supported HTTPS source archive URL".into(),
                    });
                    continue;
                }
            };

            if !is_hex(&source.sha256, 64) {
                quarantine.push(QuarantineEntry {
                    ecosystem: Ecosystem::Conan,
                    upstream_name: port.clone(),
                    version: Some(raw_version),
                    upstream_ref: format!("{rel_folder}/conandata.yml"),
                    category: "invalid_checksum".into(),
                    reason: "invalid SHA-256 in conandata.yml".into(),
                });
                continue;
            }

            // Load and validate patches for this version if declared.
            let mut patches = Vec::new();
            let mut patch_err = None;
            if let Some(patch_list) = folder_data.data.patches.get(&raw_version) {
                let folder_dir = port_dir.join(&folder);
                for p in patch_list {
                    if p.base_path
                        .as_deref()
                        .is_some_and(|bp| !bp.is_empty() && bp != ".")
                    {
                        patch_err =
                            Some(format!("patch uses non-root base_path {:?}", p.base_path));
                        break;
                    }
                    if p.patch_type.as_deref() == Some("conan") && p.patch_file.is_none() {
                        patch_err = Some("inline/non-file Conan patch unsupported".into());
                        break;
                    }
                    let Some(rel_patch) = p.patch_file.as_deref() else {
                        patch_err = Some("patch entry missing patch_file".into());
                        break;
                    };
                    let patch_path = folder_dir.join(rel_patch);
                    match fs::read(&patch_path) {
                        Ok(raw_bytes) => {
                            let bytes = match normalize_unified_patch(&raw_bytes) {
                                Ok(b) => b,
                                Err(reason) => {
                                    patch_err = Some(format!("patch {rel_patch}: {reason}"));
                                    break;
                                }
                            };
                            patches.push(RawPatch {
                                name: rel_patch.to_owned(),
                                bytes,
                            });
                        }
                        Err(e) => {
                            patch_err = Some(format!("missing patch file {rel_patch}: {e}"));
                            break;
                        }
                    }
                }
            }
            if let Some(reason) = patch_err {
                quarantine.push(QuarantineEntry {
                    ecosystem: Ecosystem::Conan,
                    upstream_name: port.clone(),
                    version: Some(raw_version),
                    upstream_ref: format!("{rel_folder}/conandata.yml"),
                    category: "unsupported_patch".into(),
                    reason,
                });
                continue;
            }

            let faithfulness = 75 + if patches.is_empty() { 5 } else { 0 };
            candidates.push(RawCandidate {
                ecosystem: Ecosystem::Conan,
                upstream_name: port.clone(),
                upstream_url: upstream_url.to_owned(),
                upstream_ref: format!("{rel_folder}/conanfile.py"),
                upstream_revision: upstream_revision.to_owned(),
                version,
                license: folder_data.license.clone(),
                homepage: folder_data.homepage.clone(),
                repo_url: None,
                repology_project: None,
                language: folder_data.language.clone(),
                source_url: url,
                sha256: Some(source.sha256.to_ascii_lowercase()),
                sha512: None,
                sha1: None,
                allow_unpinned: false,
                backend: folder_data.backend,
                detect_backend: false,
                options: folder_data.options.clone(),
                patches,
                dependencies: folder_data.dependencies.clone(),
                features: folder_data.features.clone(),
                faithfulness,
            });
        }
    }
    Ok(())
}

struct ParsedFolder {
    data: ConanData,
    license: String,
    homepage: Option<String>,
    language: Option<String>,
    backend: Backend,
    options: BTreeMap<String, String>,
    dependencies: Vec<RawDependency>,
    features: BTreeMap<String, Vec<String>>,
}

fn parse_folder(port: &str, dir: &Path) -> Result<ParsedFolder, (String, String)> {
    let conanfile_path = dir.join("conanfile.py");
    let conandata_path = dir.join("conandata.yml");
    let text = fs::read_to_string(&conanfile_path)
        .map_err(|e| ("missing_file".into(), format!("read conanfile.py: {e}")))?;
    let data_text = fs::read_to_string(&conandata_path)
        .map_err(|e| ("missing_file".into(), format!("read conandata.yml: {e}")))?;
    let data: ConanData = serde_yaml_ng::from_str(&data_text)
        .map_err(|e| ("parse_error".into(), format!("parse conandata.yml: {e}")))?;

    if let Some(name) = extract_class_attr(&text, "name") {
        if name != port {
            return Err((
                "name_mismatch".into(),
                format!("conanfile.py name {name:?} != folder {port:?}"),
            ));
        }
    }

    let raw_license = extract_license(&text).ok_or_else(|| {
        (
            "missing_license".into(),
            "no static license attribute".into(),
        )
    })?;
    let license = normalize_license(&raw_license).ok_or_else(|| {
        (
            "invalid_license".into(),
            format!("non-SPDX Conan license {raw_license:?}"),
        )
    })?;

    let homepage = extract_class_attr(&text, "homepage")
        .or_else(|| extract_class_attr(&text, "url"))
        .and_then(|u| normalize_homepage(&u));

    let language = detect_language(&text);

    // Detect backend statically.
    let backend = detect_backend(&text).ok_or_else(|| {
        (
            "unsupported_backend".into(),
            "no static CMake, Meson, or Autotools build detected".into(),
        )
    })?;

    // Check for untranslatable dynamic build/package mutations.
    let default_bools = extract_default_options(&text);
    if let Some(reason) = check_untranslatable_python(&text, backend, &default_bools) {
        return Err(("dynamic_recipe".into(), reason));
    }

    let (dependencies, features) = extract_dependencies(&text)?;
    let options = extract_static_options(&text, backend, &default_bools);

    Ok(ParsedFolder {
        data,
        license,
        homepage,
        language,
        backend,
        options,
        dependencies,
        features,
    })
}

fn pick_https_archive_url(urls: &ConanUrls) -> Option<String> {
    let list: Vec<&str> = match urls {
        ConanUrls::Single(s) => vec![s.as_str()],
        ConanUrls::Mirrors(v) => v.iter().map(String::as_str).collect(),
    };
    list.into_iter()
        .find_map(|u| validate_https_url(u).filter(|v| has_supported_archive_ext(v)))
}

fn extract_class_attr(text: &str, key: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.trim();
        let indent = line.len() - line.trim_start().len();
        if indent == 0 || indent > 8 || trimmed.starts_with('#') {
            continue;
        }
        if let Some((lhs, rhs)) = trimmed.split_once('=') {
            if lhs.trim() == key {
                let val = strip_python_comment(rhs.trim());
                if let Some(lit) = python_string_literal(val) {
                    return Some(lit.to_owned());
                }
            }
        }
    }
    None
}

fn extract_license(text: &str) -> Option<String> {
    if let Some(single) = extract_class_attr(text, "license") {
        return Some(single);
    }
    // Handle tuple license like: license = ("MIT", "Apache-2.0")
    for line in text.lines() {
        let trimmed = line.trim();
        let indent = line.len() - line.trim_start().len();
        if indent == 0 || indent > 8 || trimmed.starts_with('#') {
            continue;
        }
        if let Some((lhs, rhs)) = trimmed.split_once('=') {
            if lhs.trim() == "license" {
                let val = strip_python_comment(rhs.trim());
                if let Some(inner) = val
                    .strip_prefix('(')
                    .and_then(|s| s.strip_suffix(')'))
                    .or_else(|| val.strip_prefix('[').and_then(|s| s.strip_suffix(']')))
                {
                    let parts: Option<Vec<&str>> = inner
                        .split(',')
                        .map(|p| p.trim())
                        .filter(|p| !p.is_empty())
                        .map(python_string_literal)
                        .collect();
                    if let Some(parts) = parts {
                        if !parts.is_empty() {
                            return Some(parts.join(" OR "));
                        }
                    }
                }
            }
        }
    }
    None
}

fn detect_language(text: &str) -> Option<String> {
    if text.contains("self.settings.rm_safe(\"compiler.libcxx\")")
        || text.contains("self.settings.rm_safe(\"compiler.cppstd\")")
        || text.contains("languages = \"C\"")
    {
        Some("c".into())
    } else {
        Some("c++".into())
    }
}

fn detect_backend(text: &str) -> Option<Backend> {
    let has_cmake = text.contains("CMake(self)") || text.contains("cmake_layout(self");
    let has_meson = text.contains("Meson(self)") || text.contains("meson_layout(self");
    let has_autotools = text.contains("Autotools(self)");
    // Reject header-only packages that have no build system (they need recipe/copy rules)
    if text.contains("package_type = \"header-library\"") && !has_cmake && !has_meson {
        return None;
    }
    if has_cmake && !has_meson && !has_autotools {
        Some(Backend::Cmake)
    } else if has_meson && !has_cmake && !has_autotools {
        Some(Backend::Meson)
    } else if has_autotools && !has_cmake && !has_meson {
        Some(Backend::Autotools)
    } else {
        None
    }
}

fn extract_default_options(text: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let mut in_block = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if !in_block {
            if trimmed.starts_with("default_options") && trimmed.contains('{') {
                in_block = true;
            } else {
                continue;
            }
        }
        if let Some((k_part, v_part)) = trimmed.split_once(':') {
            let k_clean = k_part.trim().trim_start_matches('{').trim();
            if let Some(k) = python_string_literal(k_clean) {
                let v = strip_python_comment(v_part.trim())
                    .trim_end_matches('}')
                    .trim_end_matches(',')
                    .trim();
                match v {
                    "True" => {
                        map.insert(k.to_owned(), "ON".to_owned());
                    }
                    "False" => {
                        map.insert(k.to_owned(), "OFF".to_owned());
                    }
                    _ => {
                        if let Some(lit) = python_string_literal(v) {
                            if lit != "auto" {
                                map.insert(k.to_owned(), lit.to_owned());
                            }
                        }
                    }
                }
            }
        }
        if trimmed.contains('}') {
            in_block = false;
        }
    }
    map
}

fn eval_static_conan_rhs(
    rhs: &str,
    defaults: &BTreeMap<String, String>,
    assigned: &BTreeMap<(&'static str, String), String>,
) -> Option<String> {
    let rhs = strip_python_comment(rhs.trim());
    match rhs {
        "True" => return Some("ON".to_owned()),
        "False" | "is_msvc_static_runtime(self)" => return Some("OFF".to_owned()),
        _ => {}
    }
    if rhs.contains("tools.build:skip_test") {
        return Some("OFF".to_owned());
    }
    for prefix in ["tc.cache_variables[", "tc.variables["] {
        if let Some(inner) = rhs.strip_prefix(prefix).and_then(|s| s.strip_suffix(']')) {
            if let Some(k) = python_string_literal(inner.trim()) {
                return assigned.get(&(prefix, k.to_owned())).cloned();
            }
        }
    }
    if let Some(lit) = python_string_literal(rhs) {
        return Some(lit.to_owned());
    }
    if rhs.parse::<i64>().is_ok() {
        return Some(rhs.to_owned());
    }
    let (negated, inner) = if let Some(rest) = rhs.strip_prefix("not ") {
        (true, rest.trim())
    } else {
        (false, rhs)
    };
    let inner = inner
        .strip_prefix("bool(")
        .and_then(|s| s.strip_suffix(')'))
        .map(str::trim)
        .unwrap_or(inner);
    if let Some(opt) = inner
        .strip_prefix("self.options.")
        .filter(|s| s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
    {
        let default_val = defaults
            .get(opt)
            .map(String::as_str)
            .or_else(|| (opt == "shared").then_some("OFF"))
            .or_else(|| (opt == "fPIC").then_some("ON"))?;
        if negated {
            return match default_val {
                "ON" => Some("OFF".to_owned()),
                "OFF" => Some("ON".to_owned()),
                _ => None,
            };
        }
        return Some(default_val.to_owned());
    }
    if let Some(args) = inner
        .strip_prefix("self.options.get_safe(")
        .and_then(|s| s.strip_suffix(')'))
    {
        let mut parts = args.splitn(2, ',');
        let opt = python_string_literal(parts.next()?.trim())?;
        let fallback = parts.next().and_then(|s| match s.trim() {
            "True" => Some("ON"),
            "False" => Some("OFF"),
            other => python_string_literal(other),
        });
        let default_val = defaults.get(opt).map(String::as_str).or(fallback)?;
        if negated {
            return match default_val {
                "ON" => Some("OFF".to_owned()),
                "OFF" => Some("ON".to_owned()),
                _ => None,
            };
        }
        return Some(default_val.to_owned());
    }
    None
}

fn check_untranslatable_python(
    text: &str,
    backend: Backend,
    defaults: &BTreeMap<String, String>,
) -> Option<String> {
    // Reject recipes that rewrite upstream build files or invoke custom tools/scripts.
    let forbidden = [
        (
            "replace_in_file(",
            "mutates source files with replace_in_file()",
        ),
        ("save(self,", "generates synthetic files with save()"),
        (
            "self.run(",
            "executes arbitrary shell commands via self.run()",
        ),
        ("exports_sources =", "bundles custom Conan export files"),
        ("exports_sources=", "bundles custom Conan export files"),
        ("MSBuild(", "uses mixed MSBuild logic"),
        ("NMakeToolchain(", "uses NMakeToolchain"),
        ("VisualStudioBuildEnvironment(", "uses legacy VS build env"),
        (
            "AutoToolsBuildEnvironment(",
            "uses legacy Conan v1 autotools",
        ),
    ];
    for (needle, msg) in forbidden {
        if text.contains(needle) {
            return Some(msg.into());
        }
    }
    // Check if package() copies headers/libs manually outside install().
    if let Some(pkg_body) = extract_method_body(text, "package") {
        for line in pkg_body.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('#') || trimmed.is_empty() {
                continue;
            }
            if trimmed.starts_with("copy(self,")
                && !trimmed.contains("licenses")
                && !trimmed.contains("LICENSE")
                && !trimmed.contains("COPYING")
                && !trimmed.contains("COPYRIGHT")
            {
                return Some("package() manually copies build artifacts".into());
            }
        }
    }
    // Check if generate() sets dynamic toolchain variables beyond simple static booleans.
    if backend == Backend::Cmake {
        if let Some(gen_body) = extract_method_body(text, "generate") {
            let base_indent = gen_body
                .lines()
                .find(|l| !l.trim().is_empty())
                .map(|l| l.len() - l.trim_start().len())
                .unwrap_or(0);
            let mut assigned: BTreeMap<(&'static str, String), String> = BTreeMap::new();
            for line in gen_body.lines() {
                let trimmed = line.trim();
                let indent = line.len() - line.trim_start().len();
                let (prefix, rest) = if let Some(r) = trimmed.strip_prefix("tc.cache_variables[") {
                    ("tc.cache_variables[", r)
                } else if let Some(r) = trimmed.strip_prefix("tc.variables[") {
                    ("tc.variables[", r)
                } else {
                    continue;
                };
                if let Some((key_part, rhs)) =
                    rest.split_once("]=").or_else(|| rest.split_once("] ="))
                {
                    match eval_static_conan_rhs(rhs, defaults, &assigned) {
                        Some(val) => {
                            if let Some(k) = python_string_literal(key_part.trim()) {
                                if indent <= base_indent {
                                    assigned.insert((prefix, k.to_owned()), val);
                                } else {
                                    assigned.remove(&(prefix, k.to_owned()));
                                }
                            }
                        }
                        None => {
                            return Some(format!(
                                "generate() sets dynamic CMake variable: {trimmed}"
                            ));
                        }
                    }
                } else {
                    return Some(format!("generate() sets dynamic CMake variable: {trimmed}"));
                }
            }
        }
    }
    None
}

fn extract_static_options(
    text: &str,
    backend: Backend,
    defaults: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut opts = BTreeMap::new();
    let mut assigned: BTreeMap<(&'static str, String), String> = BTreeMap::new();
    if backend == Backend::Cmake {
        if let Some(gen_body) = extract_method_body(text, "generate") {
            let base_indent = gen_body
                .lines()
                .find(|l| !l.trim().is_empty())
                .map(|l| l.len() - l.trim_start().len())
                .unwrap_or(0);
            for line in gen_body.lines() {
                let trimmed = line.trim();
                let indent = line.len() - line.trim_start().len();
                let (prefix, rest) = if let Some(r) = trimmed.strip_prefix("tc.cache_variables[") {
                    ("tc.cache_variables[", r)
                } else if let Some(r) = trimmed.strip_prefix("tc.variables[") {
                    ("tc.variables[", r)
                } else {
                    continue;
                };
                if let Some((key_part, rhs)) =
                    rest.split_once("]=").or_else(|| rest.split_once("] ="))
                {
                    let Some(key) = python_string_literal(key_part.trim()) else {
                        continue;
                    };
                    if let Some(v) = eval_static_conan_rhs(rhs, defaults, &assigned) {
                        if indent <= base_indent {
                            assigned.insert((prefix, key.to_owned()), v.clone());
                        } else {
                            assigned.remove(&(prefix, key.to_owned()));
                        }
                        if !key.is_empty() && !key.chars().any(char::is_control) {
                            opts.insert(format!("cmake.{key}"), v);
                        }
                    }
                }
            }
        }
    }
    opts
}

type ExtractedDeps = (Vec<RawDependency>, BTreeMap<String, Vec<String>>);

fn extract_dependencies(text: &str) -> Result<ExtractedDeps, (String, String)> {
    let mut deps: Vec<RawDependency> = Vec::new();
    let mut features: BTreeMap<String, Vec<String>> = BTreeMap::new();

    if let Some(body) = extract_method_body(text, "requirements") {
        let mut current_opt_feature: Option<(String, usize)> = None;
        let mut current_cfg: Option<(dorn_core::cfg::CfgExpr, usize)> = None;
        for line in body.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let indent = line.len() - line.trim_start().len();
            if let Some((_, if_indent)) = &current_opt_feature {
                if indent <= *if_indent {
                    current_opt_feature = None;
                }
            }
            if let Some((_, if_indent)) = &current_cfg {
                if indent <= *if_indent {
                    current_cfg = None;
                }
            }
            // Handle simple `if self.options.with_foo:`, `if self.options.get_safe("with_foo"):`,
            // and `if self.settings.os == "Linux":` / `in ["Linux", "FreeBSD"]`.
            if let Some(rest) = trimmed
                .strip_prefix("if ")
                .and_then(|s| s.strip_suffix(':'))
            {
                let cond = rest.trim();
                if let Some(opt_name) = cond
                    .strip_prefix("self.options.")
                    .filter(|s| s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
                {
                    let feat = opt_name.replace('_', "-");
                    current_opt_feature = Some((feat, indent));
                    continue;
                }
                if let Some(arg) = cond
                    .strip_prefix("self.options.get_safe(")
                    .and_then(|s| s.strip_suffix(')'))
                {
                    if let Some(opt_name) = python_string_literal(arg.trim())
                        .filter(|s| s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
                    {
                        let feat = opt_name.replace('_', "-");
                        current_opt_feature = Some((feat, indent));
                        continue;
                    }
                }
                if let Some(cfg_expr) = parse_conan_os_cond(cond) {
                    current_cfg = Some((cfg_expr, indent));
                    continue;
                }
                return Err((
                    "dynamic_dependencies".into(),
                    format!("untranslated conditional in requirements(): {trimmed}"),
                ));
            }
            if trimmed.starts_with("elif ") || trimmed.starts_with("else:") {
                return Err((
                    "dynamic_dependencies".into(),
                    format!("untranslated branch in requirements(): {trimmed}"),
                ));
            }
            if let Some(call) = trimmed.strip_prefix("self.requires(") {
                let Some(arg) = call.split([',', ')']).next() else {
                    return Err((
                        "dynamic_dependencies".into(),
                        format!("malformed self.requires: {trimmed}"),
                    ));
                };
                let Some(reference) = python_string_literal(arg.trim()) else {
                    return Err((
                        "dynamic_dependencies".into(),
                        format!("dynamic self.requires reference: {trimmed}"),
                    ));
                };
                let (dep_name, req) = parse_conan_ref(reference).ok_or_else(|| {
                    (
                        "invalid_dependency".into(),
                        format!("unparseable Conan requirement {reference:?}"),
                    )
                })?;
                let optional = current_opt_feature.is_some();
                if let Some((feat, _)) = &current_opt_feature {
                    features
                        .entry(feat.clone())
                        .or_default()
                        .push(format!("dep:{dep_name}"));
                }
                if !deps.iter().any(|d| d.upstream_name == dep_name) {
                    deps.push(RawDependency {
                        upstream_name: dep_name,
                        req,
                        cfg: current_cfg.as_ref().map(|(c, _)| c.clone()),
                        features: Vec::new(),
                        optional,
                        default_features: true,
                    });
                }
            }
        }
    }

    Ok((deps, features))
}

fn parse_conan_os_cond(cond: &str) -> Option<dorn_core::cfg::CfgExpr> {
    let expr = match cond {
        "self.settings.os == \"Linux\"" | "self.settings.os == 'Linux'" => "target_os == \"linux\"",
        "self.settings.os == \"Windows\"" | "self.settings.os == 'Windows'" => {
            "target_os == \"windows\""
        }
        "self.settings.os == \"Macos\"" | "self.settings.os == 'Macos'" => "target_os == \"macos\"",
        "self.settings.os in [\"Linux\", \"FreeBSD\"]"
        | "self.settings.os in (\"Linux\", \"FreeBSD\")"
        | "self.settings.os in [\"FreeBSD\", \"Linux\"]"
        | "self.settings.os in (\"FreeBSD\", \"Linux\")" => {
            "target_os == \"linux\" || target_os == \"freebsd\""
        }
        _ => return None,
    };
    expr.parse().ok()
}

fn parse_conan_ref(reference: &str) -> Option<(String, VersionReq)> {
    let base = reference.split('#').next()?;
    let (name, ver) = base.split_once('/')?;
    if name.is_empty() {
        return None;
    }
    let ver = ver.trim();
    let req = if let Some(inner) = ver.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        let mut parts = Vec::new();
        for tok in inner.split_whitespace() {
            if tok.contains("include_prerelease") {
                continue;
            }
            parts.push(tok.trim_end_matches(','));
        }
        let joined = parts.join(", ");
        if joined.is_empty() || joined == "*" {
            VersionReq::STAR
        } else {
            joined.parse().ok()?
        }
    } else {
        let v = parse_semver(ver)?;
        format!("^{v}").parse().ok()?
    };
    Some((name.to_owned(), req))
}

fn extract_method_body(text: &str, method: &str) -> Option<String> {
    let mut in_method = false;
    let mut def_indent = 0usize;
    let mut out = String::new();
    let needle = format!("def {method}(self");
    for line in text.lines() {
        let trimmed = line.trim();
        let indent = line.len() - line.trim_start().len();
        if !in_method {
            if trimmed.starts_with(&needle) && trimmed.ends_with(':') {
                in_method = true;
                def_indent = indent;
            }
            continue;
        }
        if !trimmed.is_empty() && !trimmed.starts_with('#') && indent <= def_indent {
            break;
        }
        out.push_str(line);
        out.push('\n');
    }
    in_method.then_some(out)
}

fn strip_python_comment(s: &str) -> &str {
    let mut quote = None;
    for (i, ch) in s.char_indices() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            }
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
        } else if ch == '#' {
            return s[..i].trim_end();
        }
    }
    s.trim()
}

fn python_string_literal(s: &str) -> Option<&str> {
    let q = s.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let rest = &s[1..];
    let end = rest.strip_suffix(q)?;
    if end.contains(q) || end.contains('\\') {
        return None;
    }
    Some(end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_conan_requirement_ranges() {
        let (name, req) = parse_conan_ref("zlib/[>=1.2.11 <2]").unwrap();
        assert_eq!(name, "zlib");
        assert!(req.matches(&semver::Version::new(1, 3, 1)));
        let (name2, req2) = parse_conan_ref("fmt/10.2.1").unwrap();
        assert_eq!(name2, "fmt");
        assert!(req2.matches(&semver::Version::new(10, 2, 1)));
    }
}
