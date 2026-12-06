//! Static reader for Arch package metadata. Never sources PKGBUILDs.

use std::collections::{BTreeMap, BTreeSet};

use dorn_index::Backend;

use crate::{
    archive::has_supported_archive_ext,
    model::{is_hex, validate_https_url},
};

pub(crate) struct Recipe {
    pub name: String,
    pub version: String,
    pub license: Option<String>,
    pub homepage: Option<String>,
    pub source: Source,
    pub backend: Option<Backend>,
    pub language: Option<String>,
    pub dependencies: BTreeSet<String>,
}

pub(crate) struct Source {
    pub url: String,
    pub sha256: Option<String>,
    pub sha512: Option<String>,
}

impl Source {
    pub fn new(url: &str, sha256: Option<&str>, sha512: Option<&str>) -> Result<Self, String> {
        let url = validate_https_url(url)
            .filter(|url| has_supported_archive_ext(url))
            .ok_or("source is not a supported HTTPS archive")?;
        let parsed = url::Url::parse(&url).map_err(|e| e.to_string())?;
        let host = parsed.host_str().ok_or("source URL has no host")?;
        if [
            "debian.org",
            "alpinelinux.org",
            "archlinux.org",
            "msys2.org",
            "anaconda.org",
            "conda.anaconda.org",
        ]
        .iter()
        .any(|domain| {
            host == *domain || host.strip_suffix(domain).is_some_and(|s| s.ends_with('.'))
        }) {
            return Err("distro-hosted archive is not an upstream source".into());
        }
        let sha256 = sha256.filter(|hash| is_hex(hash, 64));
        let sha512 = sha512.filter(|hash| is_hex(hash, 128));
        if sha256.is_none() && sha512.is_none() {
            return Err("source lacks a valid SHA-256 or SHA-512 pin".into());
        }
        Ok(Self {
            url,
            sha256: sha256.map(str::to_ascii_lowercase),
            sha512: sha512.map(str::to_ascii_lowercase),
        })
    }
}

pub(crate) fn paired_source(
    sources: &[&str],
    sha256: &[&str],
    sha512: &[&str],
) -> Result<Source, String> {
    for hashes in [sha256, sha512] {
        if !hashes.is_empty() && hashes.len() != sources.len() {
            return Err("source and hash list lengths differ".into());
        }
    }
    let mut archives = sources.iter().enumerate().filter_map(|(i, source)| {
        let url = source.split_once("::").map_or(*source, |(_, url)| url);
        has_supported_archive_ext(url).then_some((i, url))
    });
    let (i, url) = archives.next().ok_or("no supported upstream archive")?;
    if archives.next().is_some() {
        return Err("multiple source archives".into());
    }
    Source::new(url, sha256.get(i).copied(), sha512.get(i).copied())
}

pub(crate) fn dependency_names<'a>(deps: impl IntoIterator<Item = &'a str>) -> BTreeSet<String> {
    deps.into_iter()
        .filter_map(|dep| dep.split([' ', '<', '=', '>', '!']).next())
        .filter(|name| {
            !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.+".contains(&b))
        })
        .map(str::to_owned)
        .collect()
}

pub(crate) fn tool_backend(tools: &BTreeSet<String>) -> Option<Backend> {
    match (
        tools.contains("cmake"),
        tools.contains("meson"),
        tools.contains("autoconf"),
    ) {
        (true, false, _) => Some(Backend::Cmake),
        (false, true, _) => Some(Backend::Meson),
        (false, false, true) => Some(Backend::Autotools),
        _ => None,
    }
}

pub(crate) fn parse_arch(text: &str) -> Result<Recipe, String> {
    let mut base: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut packages: BTreeMap<&str, BTreeMap<&str, Vec<&str>>> = BTreeMap::new();
    let mut current = &mut base;
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = line.split_once(" = ").ok_or("malformed .SRCINFO field")?;
        if key == "pkgname" {
            if packages.contains_key(value) {
                return Err("duplicate .SRCINFO pkgname".into());
            }
            current = packages.entry(value).or_default();
        } else {
            current.entry(key).or_default().push(value);
        }
    }
    let vals = |key| base.get(key).map_or(&[][..], Vec::as_slice);
    let single = |key| match vals(key) {
        [value] => Some(*value),
        _ => None,
    };
    let name = single("pkgbase").ok_or("missing or duplicate pkgbase")?;
    let version = single("pkgver").ok_or("missing or duplicate pkgver")?;
    let pkg = packages
        .get(name)
        .or_else(|| {
            (packages.len() == 1)
                .then(|| packages.values().next())
                .flatten()
        })
        .ok_or("no unambiguous primary pkgname in .SRCINFO")?;
    let source_field = |key: &str| {
        ["source", "sha256sums", "sha512sums"]
            .into_iter()
            .any(|prefix| {
                key == prefix
                    || key
                        .strip_prefix(prefix)
                        .is_some_and(|suffix| suffix.starts_with('_'))
            })
    };
    if base
        .keys()
        .any(|key| key.contains('_') && source_field(key))
        || pkg.keys().any(|key| source_field(key))
    {
        return Err("architecture- or subpackage-specific .SRCINFO source".into());
    }
    let source = paired_source(vals("source"), vals("sha256sums"), vals("sha512sums"))?;
    let tools = dependency_names(vals("makedepends").iter().copied());
    let mut dependencies = dependency_names(
        pkg.get("depends")
            .map_or_else(|| vals("depends"), Vec::as_slice)
            .iter()
            .copied(),
    );
    dependencies.remove(name);
    let licenses = pkg
        .get("license")
        .map_or_else(|| vals("license"), Vec::as_slice);
    Ok(Recipe {
        name: name.into(),
        version: version.into(),
        license: match licenses {
            [license] => Some((*license).into()),
            _ => None,
        },
        homepage: single("url").map(str::to_owned),
        source,
        backend: tool_backend(&tools),
        language: None,
        dependencies,
    })
}
