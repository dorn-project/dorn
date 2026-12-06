//! Static OpenWrt (`<category>/<pkg>/Makefile`) importer for the packages feed or the main
//! tree's `package/`. Never runs make: only unconditional top-level `PKG_*` assignments and
//! `define Package/...` `DEPENDS`/`URL` lines are read; patches and build logic are never copied.

use std::{collections::BTreeMap, fs, path::Path};

use dorn_index::Backend;

use crate::{
    buildroot::{
        Meta, Skip, emit, expand_vars, logical_lines, make_assignments, normalize_url, rel_ref,
        skip, walk_files,
    },
    model::{Ecosystem, QuarantineEntry, RawCandidate, normalize_homepage},
};

/// Primary entries of OpenWrt's `scripts/projectsmirrors.json` (`@OPENWRT` is a mirror, not upstream).
const MIRRORS: &[(&str, &str)] = &[
    ("@SF", "https://downloads.sourceforge.net"),
    ("@GNU", "https://ftpmirror.gnu.org"),
    ("@SAVANNAH", "https://download.savannah.nongnu.org/releases"),
    ("@KERNEL", "https://cdn.kernel.org/pub"),
    ("@GNOME", "https://download.gnome.org/sources"),
    ("@APACHE", "https://archive.apache.org/dist"),
    ("@DEBIAN", "https://ftp.debian.org/debian"),
];

const NON_C_INCLUDES: &[&str] = &[
    "golang-package.mk",
    "python3-package.mk",
    "pypi.mk",
    "rust-package.mk",
    "perlmod.mk",
];

/// Provided by the OpenWrt toolchain rather than a source package.
const TOOLCHAIN_LIBS: &[&str] = &[
    "libc",
    "libpthread",
    "librt",
    "libstdcpp",
    "libatomic",
    "libgcc",
    "libdl",
    "libm",
];

/// Scan an OpenWrt package tree (`<root>/package/` if present, else `<root>`).
pub fn scan_openwrt(
    root: &Path,
    upstream_url: &str,
    upstream_revision: &str,
    candidates: &mut Vec<RawCandidate>,
    quarantine: &mut Vec<QuarantineEntry>,
) -> Result<(), String> {
    let base = if root.join("package").is_dir() {
        root.join("package")
    } else {
        root.to_path_buf()
    };
    let mut files = Vec::new();
    walk_files(&base, &mut files)?;
    let mut makefiles = Vec::new();
    for path in files {
        if path.file_name().is_some_and(|n| n == "Makefile") {
            let text =
                fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
            if text.contains("$(INCLUDE_DIR)/package.mk") {
                let vars = make_assignments(&text);
                makefiles.push((path, text, vars));
            }
        }
    }

    // Package DEPENDS name binary packages; map them to the source package defining them.
    let mut bin_to_src: BTreeMap<String, String> = BTreeMap::new();
    for (_, text, vars) in &makefiles {
        if let Some(src) = vars
            .get("PKG_NAME")
            .and_then(|n| expand_vars(n, vars, &[], 0))
        {
            for bin in package_blocks(text, vars).keys() {
                bin_to_src.entry(bin.clone()).or_insert_with(|| src.clone());
            }
        }
    }

    for (path, text, vars) in &makefiles {
        let dir_name = path
            .parent()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let name = vars
            .get("PKG_NAME")
            .and_then(|n| expand_vars(n, vars, &[], 0))
            .unwrap_or(dir_name);
        emit(
            Ecosystem::Openwrt,
            &name,
            &rel_ref(root, path),
            (upstream_url, upstream_revision),
            parse_makefile(&name, text, vars, &bin_to_src),
            candidates,
            quarantine,
        );
    }
    Ok(())
}

/// `define Package/<name>` blocks (top-level names only) with their body lines; `Default`
/// templates (`Package/<name>/Default`) are folded into `<name>`.
fn package_blocks(text: &str, vars: &BTreeMap<String, String>) -> BTreeMap<String, Vec<String>> {
    let mut blocks: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut cur: Option<String> = None;
    for line in logical_lines(text) {
        let t = line.trim();
        if let Some(name) = t.strip_prefix("define Package/") {
            cur = expand_vars(name.trim(), vars, &[], 0)
                .map(|n| {
                    n.strip_suffix("/Default")
                        .map(ToOwned::to_owned)
                        .unwrap_or(n)
                })
                .filter(|n| !n.contains('/'));
            if let Some(n) = &cur {
                blocks.entry(n.clone()).or_default();
            }
        } else if t == "endef" {
            cur = None;
        } else if let Some(n) = &cur {
            blocks.entry(n.clone()).or_default().push(t.to_owned());
        }
    }
    blocks
}

fn parse_makefile(
    name: &str,
    text: &str,
    vars: &BTreeMap<String, String>,
    bin_to_src: &BTreeMap<String, String>,
) -> Result<Meta, Skip> {
    let expand = |key: &str| {
        vars.get(key)
            .map(|v| {
                expand_vars(v, vars, &[], 0)
                    .ok_or_else(|| skip("dynamic_recipe", format!("{key} needs evaluation")))
            })
            .transpose()
    };
    if let Some(proto) = vars.get("PKG_SOURCE_PROTO") {
        return Err(skip(
            "vcs_source",
            format!("PKG_SOURCE_PROTO {proto} has no upstream tarball"),
        ));
    }
    if let Some(inc) = NON_C_INCLUDES.iter().find(|i| text.contains(**i)) {
        return Err(skip(
            "unsupported_language",
            format!("includes {inc} (not C/C++)"),
        ));
    }
    if !text.contains("BuildPackage") {
        return Err(skip(
            "unsupported_backend",
            "no BuildPackage (kernel module or host tool)",
        ));
    }
    let fixup = vars
        .get("PKG_FIXUP")
        .map(String::as_str)
        .unwrap_or_default();
    let backend = if text.contains("$(INCLUDE_DIR)/cmake.mk") {
        Backend::Cmake
    } else if text.contains("$(INCLUDE_DIR)/meson.mk") {
        Backend::Meson
    } else if !text.contains("define Build/Configure")
        && (fixup.contains("autoreconf")
            || fixup.contains("libtool")
            || text.contains("CONFIGURE_ARGS"))
    {
        Backend::Autotools
    } else {
        return Err(skip(
            "unsupported_backend",
            "no cmake.mk/meson.mk or autotools configure markers",
        ));
    };

    let version =
        expand("PKG_VERSION")?.ok_or_else(|| skip("missing_version", "no PKG_VERSION"))?;
    let source = expand("PKG_SOURCE")?.ok_or_else(|| skip("missing_source", "no PKG_SOURCE"))?;
    let urls =
        expand("PKG_SOURCE_URL")?.ok_or_else(|| skip("missing_source", "no PKG_SOURCE_URL"))?;
    let site = urls
        .split_whitespace()
        .map(|u| match u.split_once('/') {
            Some((m, rest)) if m.starts_with('@') => MIRRORS
                .iter()
                .find(|(k, _)| *k == m)
                .map(|(_, base)| format!("{base}/{rest}"))
                .unwrap_or_else(|| u.to_owned()),
            _ => u.to_owned(),
        })
        .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
        .min_by_key(|u| !u.starts_with("https://"))
        .ok_or_else(|| skip("non_https_source", format!("no HTTP(S) upstream in {urls}")))?;
    // A trailing `?` makes the download name a query string: the URL is already the archive.
    let source_url = normalize_url(&match site.strip_suffix('?') {
        Some(archive) => archive.to_owned(),
        None => format!("{}/{source}", site.trim_end_matches('/')),
    });

    let blocks = package_blocks(text, vars);
    let mut raw_license = expand("PKG_LICENSE")?.unwrap_or_default();
    if raw_license.is_empty() {
        // Some feeds only declare per-binary `LICENSE:=` inside `define Package/...`.
        let mut per_package: Vec<String> = Vec::new();
        for value in blocks
            .values()
            .flatten()
            .filter_map(|l| l.strip_prefix("LICENSE:="))
        {
            for w in value.split_whitespace() {
                if !per_package.iter().any(|p| p == w) {
                    per_package.push(w.to_owned());
                }
            }
        }
        raw_license = per_package.join(" ");
    }
    let words: Vec<&str> = raw_license
        .split([' ', ','])
        .filter(|w| !w.is_empty())
        .collect();
    let license = if words
        .iter()
        .any(|w| matches!(w.to_ascii_uppercase().as_str(), "OR" | "AND" | "WITH"))
    {
        words.join(" ")
    } else {
        // OpenWrt lists every license that applies, space-separated.
        words.join(" AND ")
    };

    let mut deps = Vec::new();
    let mut homepage = None;
    for line in blocks.values().flatten() {
        if let Some((key, value)) = line.split_once(":=").or_else(|| line.split_once("+=")) {
            match key.trim() {
                "DEPENDS" => {
                    for tok in value.split_whitespace() {
                        let bin = tok.trim_start_matches('+');
                        if bin.is_empty() || bin.contains(['$', ':', '@', '!']) {
                            continue;
                        }
                        let src = bin_to_src.get(bin).map(String::as_str).unwrap_or(bin);
                        if src != name && !TOOLCHAIN_LIBS.contains(&bin) {
                            deps.push(src.to_owned());
                        }
                    }
                }
                "URL" if homepage.is_none() => {
                    homepage = expand_vars(value.trim(), vars, &[], 0)
                        .as_deref()
                        .and_then(normalize_homepage);
                }
                _ => {}
            }
        }
    }
    for tok in vars
        .get("PKG_BUILD_DEPENDS")
        .map(String::as_str)
        .unwrap_or_default()
        .split_whitespace()
    {
        if !tok.contains(['$', ':', '/', '@', '!']) {
            deps.push(tok.to_owned());
        }
    }

    Ok(Meta {
        version,
        source_url,
        sha256: expand("PKG_HASH")?.unwrap_or_default().to_ascii_lowercase(),
        sha512: String::new(),
        license,
        backend,
        homepage,
        deps,
    })
}
