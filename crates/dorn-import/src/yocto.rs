//! Static Yocto/OpenEmbedded (`recipes-*/**/<pn>_<pv>.bb`) importer. Never runs BitBake:
//! only column-0 assignments, `inherit` lines and local `require`/`include` files are read;
//! anything needing inline Python or class-provided values is skipped.

use std::{
    collections::BTreeMap,
    fs,
    path::{Component, Path},
};

use dorn_index::Backend;

use crate::{
    buildroot::{
        Meta, Skip, emit, expand_vars, logical_lines, normalize_url, rel_ref, skip, walk_files,
    },
    model::{Ecosystem, QuarantineEntry, RawCandidate, normalize_homepage},
};

/// `meta/conf/bitbake.conf` mirror defaults (HTTPS ones only) and `github-releases.bbclass`.
const MIRRORS: &[(&str, &str)] = &[
    ("APACHE_MIRROR", "https://archive.apache.org/dist"),
    ("GNOME_MIRROR", "https://download.gnome.org/sources/"),
    ("GNU_MIRROR", "https://ftpmirror.gnu.org/"),
    ("GNUPG_MIRROR", "https://www.gnupg.org/ftp/gcrypt"),
    ("KERNELORG_MIRROR", "https://cdn.kernel.org/pub"),
    (
        "SAVANNAH_GNU_MIRROR",
        "https://download.savannah.gnu.org/releases",
    ),
    (
        "SAVANNAH_NONGNU_MIRROR",
        "https://download.savannah.nongnu.org/releases",
    ),
    ("SOURCEFORGE_MIRROR", "https://downloads.sourceforge.net"),
    ("XLIBS_MIRROR", "https://xlibs.freedesktop.org/release"),
    ("XORG_MIRROR", "https://www.x.org/releases/"),
    (
        "GITHUB_BASE_URI",
        "https://github.com/${BPN}/${BPN}/releases/",
    ),
];

const NON_C_CLASSES: &[&str] = &[
    "cargo",
    "cargo_c",
    "cargo_common",
    "cpan",
    "cpan_build",
    "go",
    "go-mod",
    "go-vendor",
    "image",
    "kernel",
    "module",
    "npm",
    "packagegroup",
    "pypi",
    "rust",
    "setuptools3",
];

/// Scan an OpenEmbedded layer tree (e.g. `openembedded-core` or `meta-openembedded`).
pub fn scan_yocto(
    root: &Path,
    upstream_url: &str,
    upstream_revision: &str,
    candidates: &mut Vec<RawCandidate>,
    quarantine: &mut Vec<QuarantineEntry>,
) -> Result<(), String> {
    let root = &fs::canonicalize(root)
        .map_err(|e| format!("resolve Yocto snapshot {}: {e}", root.display()))?;
    let mut files = Vec::new();
    walk_files(root, &mut files)?;
    for path in files {
        let rel = rel_ref(root, &path);
        if path.extension().is_none_or(|e| e != "bb")
            || !rel.split('/').any(|c| c.starts_with("recipes-"))
        {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let (pn, pv) = match stem.split_once('_') {
            Some((pn, pv)) => (pn, Some(pv)),
            None => (stem, None),
        };
        emit(
            Ecosystem::Yocto,
            pn,
            &rel,
            (upstream_url, upstream_revision),
            parse_recipe(root, &path, pn, pv),
            candidates,
            quarantine,
        );
    }
    Ok(())
}

#[derive(Default)]
struct Recipe {
    vars: BTreeMap<String, String>,
    deferred: Vec<(String, bool, String)>,
    inherits: Vec<String>,
    sha256: BTreeMap<String, String>,
    sha512: BTreeMap<String, String>,
}

fn parse_recipe(root: &Path, path: &Path, pn: &str, pv: Option<&str>) -> Result<Meta, Skip> {
    let mut r = Recipe::default();
    r.vars.insert("PN".into(), pn.into());
    r.vars.insert("BPN".into(), pn.into());
    r.vars.insert("BP".into(), "${BPN}-${PV}".into());
    r.vars.insert("P".into(), "${PN}-${PV}".into());
    if let Some(pv) = pv {
        r.vars.insert("PV".into(), pv.into());
    }
    load(root, path, &mut r, 0)?;
    for (name, prepend, value) in r.deferred {
        let base = r.vars.entry(name).or_default();
        if prepend {
            base.insert_str(0, &value);
        } else {
            base.push_str(&value);
        }
    }

    if let Some(class) = r.inherits.iter().find(|c| {
        NON_C_CLASSES.contains(&c.as_str()) || c.starts_with("python_") || c.starts_with("nodejs")
    }) {
        return Err(skip(
            "unsupported_language",
            format!("inherits {class} (not C/C++)"),
        ));
    }
    let backend = r
        .inherits
        .iter()
        .find_map(|c| match c.as_str() {
            "cmake" => Some(Backend::Cmake),
            "meson" => Some(Backend::Meson),
            "autotools" | "autotools-brokensep" => Some(Backend::Autotools),
            _ => None,
        })
        .ok_or_else(|| skip("unsupported_backend", "no cmake/meson/autotools inherit"))?;

    let expand = |key: &str| {
        r.vars
            .get(key)
            .map(|v| {
                expand_vars(v, &r.vars, MIRRORS, 0)
                    .ok_or_else(|| skip("dynamic_recipe", format!("{key} needs evaluation")))
            })
            .transpose()
    };

    let raw_pv = r.vars.get("PV").cloned().unwrap_or_default();
    if raw_pv.contains("git") || raw_pv.contains("SRCPV") || raw_pv.contains("AUTOINC") {
        return Err(skip(
            "vcs_source",
            format!("PV {raw_pv:?} tracks a VCS revision"),
        ));
    }
    let version = expand("PV")?.ok_or_else(|| skip("missing_version", "no PV"))?;

    let src_uri = expand("SRC_URI")?.ok_or_else(|| skip("missing_source", "no static SRC_URI"))?;
    let remote: Vec<&str> = src_uri
        .split_whitespace()
        .filter(|u| !u.starts_with("file://"))
        .collect();
    let entry = match remote.as_slice() {
        [] => return Err(skip("missing_source", "SRC_URI has no remote source")),
        [one] => *one,
        _ => {
            return Err(skip(
                "unsupported_source",
                format!("SRC_URI has {} remote sources", remote.len()),
            ));
        }
    };
    let mut params = entry.split(';');
    let url = params.next().unwrap_or_default();
    if !(url.starts_with("https://") || url.starts_with("http://") || url.starts_with("ftp://")) {
        return Err(skip(
            "vcs_source",
            format!("SRC_URI {url} is not a tarball"),
        ));
    }
    let name = params
        .find_map(|p| p.strip_prefix("name="))
        .unwrap_or_default();
    let sha256 = r.sha256.get(name).map(String::as_str).unwrap_or_default();
    let sha256 = expand_vars(sha256, &r.vars, MIRRORS, 0)
        .unwrap_or_default()
        .to_ascii_lowercase();
    let sha512 = r
        .sha512
        .get(name)
        .and_then(|h| expand_vars(h, &r.vars, MIRRORS, 0))
        .unwrap_or_default()
        .to_ascii_lowercase();

    let license = expand("LICENSE")?
        .unwrap_or_default()
        .replace('&', " AND ")
        .replace('|', " OR ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");

    let deps = r
        .vars
        .get("DEPENDS")
        .map(|d| {
            d.split_whitespace()
                .filter(|t| {
                    !t.contains('$')
                        && !t.starts_with("virtual/")
                        && !t.ends_with("-native")
                        && !t.ends_with("-cross")
                })
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default();

    Ok(Meta {
        version,
        source_url: normalize_url(url),
        sha256,
        sha512,
        license,
        backend,
        homepage: expand("HOMEPAGE")
            .ok()
            .flatten()
            .as_deref()
            .and_then(normalize_homepage),
        deps,
    })
}

const OPS: &[&str] = &["??=", "?=", ":=", "+=", "=+", ".=", "=.", "="];

fn load(root: &Path, path: &Path, r: &mut Recipe, depth: u8) -> Result<(), Skip> {
    let resolved = fs::canonicalize(path)
        .map_err(|e| skip("parse_error", format!("resolve {}: {e}", path.display())))?;
    if !resolved.starts_with(root) {
        return Err(skip(
            "parse_error",
            "Yocto recipe or include escapes snapshot",
        ));
    }
    let text = fs::read_to_string(resolved)
        .map_err(|e| skip("parse_error", format!("read {}: {e}", path.display())))?;
    for line in logical_lines(&text) {
        if line.starts_with([' ', '\t', '#']) {
            continue;
        }
        let mut words = line.split_whitespace();
        match words.next() {
            Some("inherit" | "inherit_defer") => {
                for class in words {
                    if class.contains('$') {
                        return Err(skip("dynamic_recipe", "inherit needs evaluation"));
                    }
                    r.inherits.push(class.to_owned());
                }
                continue;
            }
            Some(kw @ ("require" | "include")) => {
                let target = words.next().unwrap_or_default();
                let found = expand_vars(target, &r.vars, MIRRORS, 0)
                    .and_then(|t| find_include(root, path, &t));
                match found {
                    Some(inc) if depth < 4 => load(root, &inc, r, depth + 1)?,
                    _ if kw == "require" => {
                        return Err(skip(
                            "dynamic_recipe",
                            format!("cannot resolve require {target}"),
                        ));
                    }
                    _ => {}
                }
                continue;
            }
            _ => {}
        }
        let Some(q) = line.find(['"', '\'']) else {
            continue;
        };
        let quote = line.as_bytes()[q] as char;
        let Some(value) = line[q + 1..].rsplit_once(quote).map(|(v, _)| v) else {
            continue;
        };
        let lhs = line[..q].trim();
        let Some(op) = OPS.iter().find(|op| lhs.ends_with(**op)) else {
            continue;
        };
        let name = lhs[..lhs.len() - op.len()].trim();
        let name = name.strip_prefix("export ").unwrap_or(name).trim();
        if let Some(flag) = name.strip_prefix("SRC_URI[") {
            for (suffix, map) in [("sha256sum]", &mut r.sha256), ("sha512sum]", &mut r.sha512)] {
                if let Some(key) = flag.strip_suffix(suffix) {
                    map.insert(key.trim_end_matches('.').to_owned(), value.to_owned());
                }
            }
            continue;
        }
        // Only unconditional `:append`/`:prepend` apply; other overrides are machine/class-specific.
        let (name, prepend) = match name.split_once(':') {
            None => (name, None),
            Some((base, "append")) => (base, Some(false)),
            Some((base, "prepend")) => (base, Some(true)),
            Some(_) => continue,
        };
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            continue;
        }
        if let Some(prepend) = prepend {
            r.deferred
                .push((name.to_owned(), prepend, value.to_owned()));
            continue;
        }
        let cur = r.vars.get(name).cloned();
        let new = match (*op, cur) {
            ("?=" | "??=", Some(c)) => c,
            ("+=", Some(c)) => format!("{c} {value}"),
            ("=+", Some(c)) => format!("{value} {c}"),
            (".=", Some(c)) => format!("{c}{value}"),
            ("=.", Some(c)) => format!("{value}{c}"),
            _ => value.to_owned(),
        };
        r.vars.insert(name.to_owned(), new);
    }
    Ok(())
}

/// Resolve a `require`/`include` path next to the including file or relative to its layer
/// root (BitBake searches BBPATH), refusing absolute or parent-escaping paths.
fn find_include(root: &Path, from: &Path, target: &str) -> Option<std::path::PathBuf> {
    let rel = Path::new(target);
    if !rel.components().all(|c| matches!(c, Component::Normal(_))) {
        return None;
    }
    let local = from.parent()?.join(rel);
    if local.is_file() {
        return Some(local);
    }
    from.ancestors()
        .skip(1)
        .take_while(|a| a.starts_with(root))
        .find(|a| a.join("conf/layer.conf").is_file())
        .map(|layer| layer.join(rel))
        .filter(|p| p.is_file())
}
