//! Static reader for MSYS2 PKGBUILD metadata. Never sources the file.

use crate::{
    alpine::{ShellFields, shell_backend},
    arch::{Recipe, dependency_names, paired_source},
};

pub(crate) fn parse_msys2(text: &str) -> Result<Recipe, String> {
    let fields = ShellFields::new(text);
    if fields.keys().any(|key| key.starts_with("source_")) {
        return Err("architecture-specific PKGBUILD sources".into());
    }
    let sources = fields.words("source")?;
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
    let tools: Vec<_> = tools.iter().map(|word| upstream_names(word)).collect();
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
            &sha256.iter().map(String::as_str).collect::<Vec<_>>(),
            &sha512.iter().map(String::as_str).collect::<Vec<_>>(),
        )?,
        backend: shell_backend(text, &tools),
        language: None,
        dependencies: dependency_names(deps.iter().map(String::as_str))
            .into_iter()
            .map(|name| upstream_names(&name))
            .collect(),
    })
}
