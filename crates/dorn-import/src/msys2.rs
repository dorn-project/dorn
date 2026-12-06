//! Static reader for MSYS2 PKGBUILD metadata. Never sources the file.

use std::path::Path;

use crate::{
    alpine::{ShellFields, shell_backend},
    arch::{Recipe, Scan, dependency_names, paired_source, reject_other_language},
    model::{Ecosystem, QuarantineEntry, RawCandidate},
};

/// Scan a pinned MSYS2 MINGW-packages or MSYS2-packages checkout with
/// `<package>/PKGBUILD` files, or a snapshot containing those package directories.
pub fn scan_msys2(
    root: &Path,
    upstream_url: &str,
    upstream_revision: &str,
    candidates: &mut Vec<RawCandidate>,
    quarantine: &mut Vec<QuarantineEntry>,
) -> Result<(), String> {
    Scan::new(
        root,
        Ecosystem::Msys2,
        upstream_url,
        upstream_revision,
        candidates,
        quarantine,
    )
    .read_recipes(
        |path| path.file_name().is_some_and(|name| name == "PKGBUILD"),
        |_, text| parse_msys2(text),
    )
}

pub(crate) fn parse_msys2(text: &str) -> Result<Recipe, String> {
    let fields = ShellFields::new(text);
    if fields.keys().any(|key| {
        ["source_", "sha1sums_", "sha256sums_", "sha512sums_"]
            .iter()
            .any(|prefix| key.starts_with(prefix))
    }) {
        return Err("architecture-specific PKGBUILD sources".into());
    }
    let sources = fields.words("source")?;
    let sha1 = fields.words("sha1sums")?;
    let sha256 = fields.words("sha256sums")?;
    let sha512 = fields.words("sha512sums")?;
    let names = fields.with_variable("MINGW_PACKAGE_PREFIX", "mingw-w64");
    let name = names
        .scalar("_realname")
        .or_else(|_| names.scalar("pkgbase"))
        .or_else(|_| names.scalar("pkgname"))?;
    let version = names.scalar("pkgver")?;
    let deps = names.words("depends")?;
    let tools = names.words("makedepends")?;
    let upstream_names = |word: &str| word.strip_prefix("mingw-w64-").unwrap_or(word).to_owned();
    let name = upstream_names(&name);
    let tools: Vec<_> = tools.iter().map(|word| upstream_names(word)).collect();
    reject_other_language(&name, &dependency_names(tools.iter().map(String::as_str)))?;
    let license = names.words("license")?;
    let license = match license.as_slice() {
        [license] => Some(license.strip_prefix("spdx:").unwrap_or(license).to_owned()),
        _ => None,
    };
    Ok(Recipe {
        name,
        version,
        license,
        homepage: names
            .scalar("msys2_repository_url")
            .or_else(|_| names.scalar("url"))
            .ok(),
        source: paired_source(
            &sources.iter().map(String::as_str).collect::<Vec<_>>(),
            [
                &sha1.iter().map(String::as_str).collect::<Vec<_>>(),
                &sha256.iter().map(String::as_str).collect::<Vec<_>>(),
                &sha512.iter().map(String::as_str).collect::<Vec<_>>(),
            ],
        )?,
        backend: shell_backend(text, &tools),
        language: None,
        dependencies: dependency_names(deps.iter().map(String::as_str))
            .iter()
            .map(|name| upstream_names(name))
            .collect(),
    })
}
