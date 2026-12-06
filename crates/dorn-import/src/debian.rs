//! Static reader for Debian Sources and debian/watch metadata.

use std::{collections::BTreeMap, fmt::Write as _};

use dorn_index::Backend;

use crate::arch::{Recipe, Source, dependency_names, tool_backend};

pub(crate) fn parse_debian(
    stanza: &str,
    watch: &str,
    copyright: &str,
    rules: &str,
) -> Result<Recipe, String> {
    let fields = control(stanza)?;
    let get = |key| fields.get(key).map(String::as_str);
    let name = get("Package")
        .or_else(|| get("Source"))
        .ok_or("missing Debian source name")?;
    let version = get("Version").ok_or("missing Debian source version")?;
    let version = version.split_once(':').map_or(version, |(_, v)| v);
    let (version, _) = version
        .rsplit_once('-')
        .ok_or("Debian native source has no upstream orig archive")?;
    let archive_prefix = format!("{name}_{version}.orig.tar.");
    let mut orig = None;
    let component_prefix = format!("{name}_{version}.orig-");
    for line in get("Checksums-Sha256")
        .unwrap_or("")
        .lines()
        .filter(|line| !line.trim().is_empty())
    {
        let fields: Vec<_> = line.split_whitespace().collect();
        let [hash, _, file] = fields.as_slice() else {
            return Err("invalid Debian Checksums-Sha256 record".into());
        };
        if file.starts_with(&component_prefix) && file.contains(".tar.") {
            return Err("multiple Debian orig archive components".into());
        }
        if file.starts_with(&archive_prefix) && orig.replace(*hash).is_some() {
            return Err("multiple Debian orig archive pins".into());
        }
    }
    let pin = orig.ok_or("missing Debian orig archive SHA-256")?;
    let url = watch_url(watch, version)?;
    let deps = dependency_names(
        get("Build-Depends")
            .unwrap_or("")
            .split(',')
            .filter_map(|dep| {
                let dep = dep.trim();
                (!dep.contains(['|', '[', '<'])).then_some(dep.split(':').next()?)
            }),
    );
    let backend = rules
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .flat_map(str::split_whitespace)
        .find_map(|word| match word {
            "--buildsystem=cmake" => Some(Backend::Cmake),
            "--buildsystem=meson" => Some(Backend::Meson),
            "--buildsystem=autoconf" => Some(Backend::Autotools),
            _ => None,
        })
        .or_else(|| tool_backend(&deps));
    let license = copyright.split("\n\n").find_map(|stanza| {
        let fields = control(stanza).ok()?;
        if fields.get("Files")?.trim() != "*" {
            return None;
        }
        Some(fields.get("License")?.lines().next()?.trim().to_owned())
    });
    Ok(Recipe {
        name: name.into(),
        version: version.into(),
        license,
        homepage: get("Homepage").map(str::to_owned),
        source: Source::new(&url, Some(pin), None)?,
        backend,
        language: None,
        dependencies: deps
            .into_iter()
            .filter(|dep| dep.ends_with("-dev") && !dep.starts_with("debhelper"))
            .collect(),
    })
}

pub(crate) fn control(text: &str) -> Result<BTreeMap<String, String>, String> {
    let mut fields: BTreeMap<String, String> = BTreeMap::new();
    let mut key = "";
    for line in text.lines() {
        if line.starts_with([' ', '\t']) {
            let value = fields
                .get_mut(key)
                .ok_or("orphan Debian control continuation")?;
            write!(value, "\n{}", line.trim()).expect("writing to a String cannot fail");
        } else if !line.trim().is_empty() && !line.starts_with('#') {
            let (field, value) = line.split_once(':').ok_or("invalid Debian control field")?;
            key = field;
            if fields
                .insert(key.to_owned(), value.trim().to_owned())
                .is_some()
            {
                return Err("duplicate Debian control field".into());
            }
        }
    }
    Ok(fields)
}

fn watch_url(watch: &str, version: &str) -> Result<String, String> {
    // shortcut: literal versioned URLs and legacy GitHub tag pages only, extend with a static uscan resolver.
    let mut urls = watch
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .flat_map(str::split_whitespace)
        .filter(|word| word.starts_with("https://"));
    let url = urls.next().ok_or("no HTTPS URL in Debian watch")?;
    if urls.next().is_some() {
        return Err("multiple HTTPS URLs in Debian watch".into());
    }
    if crate::archive::has_supported_archive_ext(url) && url.contains(version) {
        return Ok(url.into());
    }
    if let Some(repo) = url
        .strip_prefix("https://github.com/")
        .and_then(|s| s.strip_suffix("/tags"))
    {
        let (owner, project) = repo
            .split_once('/')
            .ok_or("invalid GitHub watch repository")?;
        if [owner, project].into_iter().any(|part| {
            part.is_empty()
                || !part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        }) {
            return Err("invalid GitHub watch repository".into());
        }
        if watch.contains("v?(") || watch.contains("/v(") {
            return Ok(format!(
                "https://github.com/{repo}/archive/refs/tags/v{version}.tar.gz"
            ));
        }
    }
    Err("cannot resolve a versioned upstream archive from Debian watch".into())
}
