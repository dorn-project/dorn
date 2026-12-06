//! Static Buildroot (`package/**/<name>/<name>.mk` + `<name>.hash`) importer.
//! Never runs make: only unconditional top-level variable assignments are read, and Buildroot
//! patches and build logic are never copied. Also hosts the Makefile-variable and tree-walk
//! helpers shared with the OpenWrt and Yocto importers.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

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

const MIRRORS: &[(&str, &str)] = &[
    ("BR2_GNU_MIRROR", "https://ftpmirror.gnu.org"),
    ("BR2_KERNEL_MIRROR", "https://cdn.kernel.org/pub"),
];

const NON_C_INFRA: &[&str] = &[
    "python-package",
    "perl-package",
    "luarocks-package",
    "golang-package",
    "cargo-package",
    "rebar-package",
    "hare-package",
];

/// Scan a Buildroot checkout (`<root>/package/`).
pub fn scan_buildroot(
    root: &Path,
    upstream_url: &str,
    upstream_revision: &str,
    candidates: &mut Vec<RawCandidate>,
    quarantine: &mut Vec<QuarantineEntry>,
) -> Result<(), String> {
    let package_dir = root.join("package");
    if !package_dir.is_dir() {
        return Err(format!(
            "missing Buildroot package/ directory in {}",
            root.display()
        ));
    }
    let mut files = Vec::new();
    walk_files(&package_dir, &mut files)?;
    for path in files {
        let Some(name) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let dir = path.parent().unwrap_or(root);
        if path.extension().is_none_or(|e| e != "mk") || dir.file_name().is_none_or(|d| d != name) {
            continue;
        }
        let parsed = fs::read_to_string(&path)
            .map_err(|e| skip("parse_error", format!("read .mk: {e}")))
            .and_then(|text| parse_package(name, dir, &text));
        emit(
            Ecosystem::Buildroot,
            name,
            &rel_ref(root, &path),
            (upstream_url, upstream_revision),
            parsed,
            candidates,
            quarantine,
        );
    }
    Ok(())
}

fn parse_package(name: &str, dir: &Path, text: &str) -> Result<Meta, Skip> {
    let infra: Vec<&str> = text
        .lines()
        .filter_map(|l| l.trim().strip_prefix("$(eval $(")?.strip_suffix("))"))
        .filter(|i| !i.starts_with("host-"))
        .collect();
    let backend = match infra.first().copied() {
        Some("cmake-package") => Backend::Cmake,
        Some("meson-package") => Backend::Meson,
        Some("autotools-package") => Backend::Autotools,
        Some(i) if NON_C_INFRA.contains(&i) => {
            return Err(skip("unsupported_language", format!("{i} is not C/C++")));
        }
        Some(i) => {
            return Err(skip(
                "unsupported_backend",
                format!("{i} needs Buildroot build logic"),
            ));
        }
        None => {
            return Err(skip(
                "unsupported_backend",
                "no target cmake/meson/autotools package infrastructure",
            ));
        }
    };

    let vars = make_assignments(text);
    let prefix = name.to_ascii_uppercase().replace(['-', '.'], "_");
    let get = |key: &str| vars.get(&format!("{prefix}_{key}"));
    let expand = |key: &str| {
        get(key)
            .map(|v| {
                expand_vars(v, &vars, MIRRORS, 0).ok_or_else(|| {
                    skip("dynamic_recipe", format!("{prefix}_{key} needs evaluation"))
                })
            })
            .transpose()
    };

    if let Some(method) = get("SITE_METHOD").filter(|m| m.as_str() != "wget") {
        return Err(skip(
            "vcs_source",
            format!("SITE_METHOD {method} has no upstream tarball"),
        ));
    }
    let version = expand("VERSION")?.ok_or_else(|| skip("missing_version", "no VERSION"))?;
    let site = expand("SITE")?.ok_or_else(|| skip("missing_source", "no SITE"))?;
    let source = expand("SOURCE")?.unwrap_or_else(|| format!("{name}-{version}.tar.gz"));
    let source_url = normalize_url(&format!("{}/{source}", site.trim_end_matches('/')));

    let hashes = fs::read_to_string(dir.join(format!("{name}.hash"))).unwrap_or_default();
    let digest = |algo: &str| {
        hashes
            .lines()
            .map(|l| l.split_whitespace().collect::<Vec<_>>())
            .find_map(|f| match f.as_slice() {
                [a, hex, file] if *a == algo && *file == source => Some(hex.to_ascii_lowercase()),
                _ => None,
            })
            .unwrap_or_default()
    };
    let (sha256, sha512) = (digest("sha256"), digest("sha512"));

    // "GPL-2.0+ (programs), LGPL-2.1+ (library)" lists every license that applies.
    let mut licenses: Vec<String> = Vec::new();
    let declaration = expand("LICENSE")?.unwrap_or_default();
    for part in declaration.split(',') {
        let part = part.trim();
        let part = part
            .split_once(" (")
            .and_then(|(license, scope)| {
                let scope = scope.strip_suffix(')')?;
                (!license.contains(char::is_whitespace)
                    && scope.chars().all(|c| c.is_ascii_alphabetic() || c == ' '))
                .then_some(license)
            })
            .unwrap_or(part);
        let part = if declaration.contains(',') && part.contains(" OR ") {
            format!("({part})")
        } else {
            part.to_owned()
        };
        if !part.is_empty() && !licenses.contains(&part) {
            licenses.push(part);
        }
    }

    let deps = get("DEPENDENCIES")
        .map(|d| {
            d.split_whitespace()
                .filter(|t| !t.contains('$') && !t.starts_with("host-"))
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default();

    // Buildroot keeps the project URL as the last line of the Config.in help text.
    let homepage = fs::read_to_string(dir.join("Config.in"))
        .unwrap_or_default()
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| l.starts_with("http") && !l.contains(' '))
        .and_then(normalize_homepage);

    Ok(Meta {
        version,
        source_url,
        sha256,
        sha512,
        license: licenses.join(" AND "),
        backend,
        homepage,
        deps,
    })
}

/// Statically extracted release metadata shared by the distribution importers.
pub(crate) struct Meta {
    pub version: String,
    pub source_url: String,
    /// Lowercase hex digests; empty when the recipe has none.
    pub sha256: String,
    pub sha512: String,
    pub license: String,
    pub backend: Backend,
    pub homepage: Option<String>,
    pub deps: Vec<String>,
}

/// Reason a recipe was not imported.
pub(crate) struct Skip {
    pub category: &'static str,
    pub reason: String,
}

pub(crate) fn skip(category: &'static str, reason: impl Into<String>) -> Skip {
    Skip {
        category,
        reason: reason.into(),
    }
}

/// Validate parsed metadata and record either a candidate or a quarantine entry.
pub(crate) fn emit(
    ecosystem: Ecosystem,
    upstream_name: &str,
    rel_ref: &str,
    (upstream_url, upstream_revision): (&str, &str),
    parsed: Result<Meta, Skip>,
    candidates: &mut Vec<RawCandidate>,
    quarantine: &mut Vec<QuarantineEntry>,
) {
    let mut version_seen = None;
    let result = parsed.and_then(|m| {
        version_seen = Some(m.version.clone());
        let version = parse_semver(&m.version)
            .ok_or_else(|| skip("non_semver", format!("non-SemVer version {:?}", m.version)))?;
        let source_url = validate_source_url(&m.source_url).ok_or_else(|| {
            skip(
                "non_https_source",
                format!("source {} is not an HTTP(S) URL", m.source_url),
            )
        })?;
        if !has_supported_archive_ext(&source_url) {
            return Err(skip(
                "unsupported_archive",
                format!("unsupported archive URL {source_url}"),
            ));
        }
        let sha256 = Some(m.sha256).filter(|h| is_hex(h, 64));
        let sha512 = Some(m.sha512).filter(|h| is_hex(h, 128));
        if sha256.is_none() && sha512.is_none() {
            return Err(skip("invalid_checksum", "no valid SHA-256 or SHA-512"));
        }
        if m.license.trim().is_empty() {
            return Err(skip("missing_license", "no license declared"));
        }
        let license = normalize_license(&m.license).ok_or_else(|| {
            skip(
                "invalid_license",
                format!("non-SPDX license {:?}", m.license),
            )
        })?;
        let mut dependencies: Vec<RawDependency> = Vec::new();
        for dep in m.deps {
            if dep != upstream_name && !dependencies.iter().any(|d| d.upstream_name == dep) {
                dependencies.push(RawDependency {
                    upstream_name: dep,
                    req: VersionReq::STAR,
                    cfg: None,
                    features: Vec::new(),
                    optional: false,
                    default_features: true,
                });
            }
        }
        Ok(RawCandidate {
            ecosystem,
            upstream_name: upstream_name.to_owned(),
            upstream_url: upstream_url.to_owned(),
            upstream_ref: rel_ref.to_owned(),
            upstream_revision: upstream_revision.to_owned(),
            version,
            license,
            homepage: m.homepage,
            repo_url: None,
            repology_project: None,
            language: None,
            source_url,
            source_fallback: None,
            sha256,
            sha512,
            sha1: None,
            allow_unpinned: false,
            backend: m.backend,
            detect_backend: false,
            options: BTreeMap::new(),
            patches: Vec::new(),
            dependencies,
            features: BTreeMap::new(),
            faithfulness: 50,
        })
    });
    match result {
        Ok(c) => candidates.push(c),
        Err(s) => quarantine.push(QuarantineEntry {
            ecosystem,
            upstream_name: upstream_name.to_owned(),
            version: version_seen,
            upstream_ref: rel_ref.to_owned(),
            category: s.category.into(),
            reason: s.reason,
        }),
    }
}

/// Recursively list regular files under `dir` in sorted order, skipping `.git` and symlinks.
pub(crate) fn walk_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .map_err(|e| format!("read {}: {e}", dir.display()))?
        .filter_map(Result::ok)
        .collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() && e.file_name() != ".git" {
            walk_files(&e.path(), out)?;
        } else if ft.is_file() {
            out.push(e.path());
        }
    }
    Ok(())
}

pub(crate) fn rel_ref(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// Join backslash-continued lines.
pub(crate) fn logical_lines(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for line in text.lines() {
        match line.strip_suffix('\\') {
            Some(head) => {
                cur.push_str(head);
                cur.push(' ');
            }
            None => {
                cur.push_str(line);
                out.push(std::mem::take(&mut cur));
            }
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Unconditional top-level make assignments (`=`, `:=`, `::=`, `?=`, `+=`); assignments inside
/// `ifeq`/`ifdef` blocks, `define` bodies, and recipe lines are ignored.
pub(crate) fn make_assignments(text: &str) -> BTreeMap<String, String> {
    let mut vars: BTreeMap<String, String> = BTreeMap::new();
    let mut cond = 0usize;
    let mut in_define = false;
    for line in logical_lines(text) {
        if line.starts_with('\t') {
            continue;
        }
        let t = line.trim();
        let word = t.split_whitespace().next().unwrap_or("");
        if in_define {
            in_define = word != "endef";
            continue;
        }
        match word {
            "define" => in_define = true,
            "ifeq" | "ifneq" | "ifdef" | "ifndef" => cond += 1,
            "endif" => cond = cond.saturating_sub(1),
            _ => {}
        }
        if cond > 0 || t.starts_with('#') || matches!(word, "define" | "endif" | "else") {
            continue;
        }
        let t = t
            .strip_prefix("export ")
            .or_else(|| t.strip_prefix("override "))
            .unwrap_or(t);
        let Some((lhs, rhs)) = t.split_once('=') else {
            continue;
        };
        let (name, op) = match lhs.as_bytes().last() {
            Some(b':') => (lhs.trim_end_matches(':'), '='),
            Some(b'?') => (&lhs[..lhs.len() - 1], '?'),
            Some(b'+') => (&lhs[..lhs.len() - 1], '+'),
            _ => (lhs, '='),
        };
        let name = name.trim();
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        {
            continue;
        }
        let value = rhs.split(" #").next().unwrap_or("").trim().to_owned();
        match op {
            '?' => {
                vars.entry(name.to_owned()).or_insert(value);
            }
            '+' => {
                let e = vars.entry(name.to_owned()).or_default();
                if !e.is_empty() && !value.is_empty() {
                    e.push(' ');
                }
                e.push_str(&value);
            }
            _ => {
                vars.insert(name.to_owned(), value);
            }
        }
    }
    vars
}

/// Expand `$(VAR)` / `${VAR}` references from `vars`, then `builtins`, plus Buildroot's
/// `$(call github|gitlab,...)` site helpers. Returns `None` for anything that would need
/// evaluation (unknown variables, functions, inline Python).
pub(crate) fn expand_vars(
    value: &str,
    vars: &BTreeMap<String, String>,
    builtins: &[(&str, &str)],
    depth: u8,
) -> Option<String> {
    if depth > 16 {
        return None;
    }
    let mut out = String::new();
    let mut rest = value;
    while let Some(pos) = rest.find('$') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 1..];
        let close = match after.chars().next()? {
            '(' => ')',
            '{' => '}',
            _ => return None,
        };
        let mut level = 0;
        let end = after.char_indices().find_map(|(i, c)| {
            if c == after.as_bytes()[0] as char {
                level += 1;
            } else if c == close {
                level -= 1;
                if level == 0 {
                    return Some(i);
                }
            }
            None
        })?;
        let inner = expand_vars(&after[1..end], vars, builtins, depth + 1)?;
        let resolved = if let Some(args) = inner.strip_prefix("call ") {
            match args
                .split(',')
                .map(str::trim)
                .collect::<Vec<_>>()
                .as_slice()
            {
                ["github", o, r, v] => format!("https://github.com/{o}/{r}/archive/{v}"),
                ["gitlab", o, r, v] => format!("https://gitlab.com/{o}/{r}/-/archive/{v}"),
                _ => return None,
            }
        } else {
            let raw = vars
                .get(&inner)
                .map(String::as_str)
                .or_else(|| builtins.iter().find(|(k, _)| *k == inner).map(|(_, v)| *v))?;
            expand_vars(raw, vars, builtins, depth + 1)?
        };
        out.push_str(&resolved);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Some(out)
}

/// Collapse duplicate path slashes (mirror bases ending in `/`) and rewrite GitHub
/// tag-archive URL variants to `https://github.com/<owner>/<repo>/archive/<ref>.tar.gz` (same bytes).
pub(crate) fn normalize_url(url: &str) -> String {
    let (scheme, rest) = url.split_once("://").unwrap_or(("", url));
    let mut path = rest.to_owned();
    while path.contains("//") {
        path = path.replace("//", "/");
    }
    let url = format!("{scheme}://{path}");
    let segs: Vec<&str> = url.split('/').collect();
    match segs.as_slice() {
        ["https:", "", "codeload.github.com", o, r, "tar.gz", git_ref] => {
            format!("https://github.com/{o}/{r}/archive/{git_ref}.tar.gz")
        }
        ["https:", "", "github.com", o, r, "archive", git_ref, file]
            if file.ends_with(".tar.gz") =>
        {
            format!("https://github.com/{o}/{r}/archive/{git_ref}.tar.gz")
        }
        _ => url,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn make_assignments_skip_conditionals_and_defines() {
        let vars = make_assignments(
            "A = 1\nB := x \\\n  y\nifeq ($(C),y)\nA = 2\nendif\ndefine X\nA = 3\nendef\nA += 4\nB ?= z\n",
        );
        assert_eq!(vars["A"], "1 4");
        assert_eq!(vars["B"], "x    y");
    }

    #[test]
    fn expands_variables_and_github_helper() {
        let vars = make_assignments("V = 1.2\nS = $(call github,o,r,v$(V))\nU = $(shell id)\n");
        assert_eq!(
            expand_vars("$(S)", &vars, MIRRORS, 0).unwrap(),
            "https://github.com/o/r/archive/v1.2"
        );
        assert!(expand_vars("$(U)", &vars, MIRRORS, 0).is_none());
        assert!(expand_vars("$(MISSING)", &vars, MIRRORS, 0).is_none());
        assert!(expand_vars("${@bb.utils.foo()}", &vars, MIRRORS, 0).is_none());
    }

    #[test]
    fn normalizes_urls() {
        assert_eq!(
            normalize_url("https://ftpmirror.gnu.org//gnu/x.tar.gz"),
            "https://ftpmirror.gnu.org/gnu/x.tar.gz"
        );
        assert_eq!(
            normalize_url("https://codeload.github.com/o/r/tar.gz/v1.0"),
            "https://github.com/o/r/archive/v1.0.tar.gz"
        );
        assert_eq!(
            normalize_url("https://github.com/o/r/archive/v1.0/r-1.0.tar.gz"),
            "https://github.com/o/r/archive/v1.0.tar.gz"
        );
    }
}
