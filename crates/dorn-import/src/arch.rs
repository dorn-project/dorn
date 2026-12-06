//! Static reader for Arch package metadata. Never sources PKGBUILDs.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use dorn_core::VersionReq;
use dorn_index::Backend;

use crate::{
    archive::has_supported_archive_ext,
    model::{
        Ecosystem, QuarantineEntry, RawCandidate, RawDependency, github_slug, is_hex,
        normalize_homepage, parse_semver, validate_source_url,
    },
    spdx_norm::normalize_license,
};

/// Scan a pinned Arch packaging checkout or a snapshot of package directories containing
/// generated `.SRCINFO` files. PKGBUILDs are not read or executed.
pub fn scan_arch(
    root: &Path,
    upstream_url: &str,
    upstream_revision: &str,
    candidates: &mut Vec<RawCandidate>,
    quarantine: &mut Vec<QuarantineEntry>,
) -> Result<(), String> {
    Scan::new(
        root,
        Ecosystem::Arch,
        upstream_url,
        upstream_revision,
        candidates,
        quarantine,
    )
    .read_recipes(
        |path| path.file_name().is_some_and(|name| name == ".SRCINFO"),
        |_, text| parse_arch(text),
    )
}

pub(crate) struct Scan<'a> {
    root: &'a Path,
    ecosystem: Ecosystem,
    upstream_url: &'a str,
    upstream_revision: &'a str,
    candidates: &'a mut Vec<RawCandidate>,
    quarantine: &'a mut Vec<QuarantineEntry>,
}

impl<'a> Scan<'a> {
    pub fn new(
        root: &'a Path,
        ecosystem: Ecosystem,
        upstream_url: &'a str,
        upstream_revision: &'a str,
        candidates: &'a mut Vec<RawCandidate>,
        quarantine: &'a mut Vec<QuarantineEntry>,
    ) -> Self {
        Self {
            root,
            ecosystem,
            upstream_url,
            upstream_revision,
            candidates,
            quarantine,
        }
    }

    pub fn read_recipes(
        mut self,
        matches: impl Fn(&Path) -> bool,
        parse: impl Fn(&Path, &str) -> Result<Recipe, String>,
    ) -> Result<(), String> {
        let mut dirs = vec![self.root.to_path_buf()];
        let mut files = Vec::<PathBuf>::new();
        while let Some(dir) = dirs.pop() {
            let read_error = |err| format!("read {}: {err}", dir.display());
            for entry in fs::read_dir(&dir).map_err(read_error)? {
                let entry = entry.map_err(read_error)?;
                let kind = entry.file_type().map_err(read_error)?;
                let path = entry.path();
                if kind.is_dir() && !entry.file_name().to_string_lossy().starts_with('.') {
                    dirs.push(path);
                } else if (kind.is_file() || kind.is_symlink()) && matches(&path) {
                    files.push(path);
                }
            }
        }
        files.sort();
        for file in files {
            let mut parent = file.parent().unwrap_or(self.root);
            if parent.file_name().is_some_and(|n| n == "recipe") {
                parent = parent.parent().unwrap_or(self.root);
            }
            let name = parent.file_name().unwrap_or_default().to_string_lossy();
            let name = name.strip_suffix("-feedstock").unwrap_or(&name);
            let relative = file
                .strip_prefix(self.root)
                .unwrap_or(&file)
                .to_string_lossy()
                .replace(std::path::MAIN_SEPARATOR, "/");
            self.push(
                &relative,
                name,
                None,
                read_recipe(&file).and_then(|text| parse(&file, &text)),
            );
        }
        Ok(())
    }

    pub fn push(
        &mut self,
        upstream_ref: &str,
        name: &str,
        version: Option<&str>,
        result: Result<Recipe, String>,
    ) {
        let quarantine =
            |name: &str, version: Option<&str>, category: &str, reason: String| QuarantineEntry {
                ecosystem: self.ecosystem,
                upstream_name: name.into(),
                upstream_ref: upstream_ref.into(),
                version: version.map(str::to_owned),
                category: category.into(),
                reason,
            };
        let recipe = match result {
            Ok(recipe) => recipe,
            Err(reason) => {
                self.quarantine
                    .push(quarantine(name, version, "unsupported_recipe", reason));
                return;
            }
        };
        let Some(version) = parse_semver(&recipe.version) else {
            self.quarantine.push(quarantine(
                &recipe.name,
                Some(&recipe.version),
                "non_semver",
                "upstream version is not SemVer".into(),
            ));
            return;
        };
        let license = if let Some(raw) = recipe.license.as_deref().filter(|s| !s.trim().is_empty())
        {
            let Some(license) = normalize_license(raw) else {
                self.quarantine.push(quarantine(
                    &recipe.name,
                    Some(&recipe.version),
                    "invalid_license",
                    format!("unmappable license {raw:?}"),
                ));
                return;
            };
            license
        } else {
            String::new()
        };
        let detect_backend =
            recipe.backend.is_none() || recipe.language.is_none() || license.is_empty();
        let homepage = recipe.homepage.as_deref().and_then(normalize_homepage);
        let repo_url = homepage
            .as_deref()
            .and_then(github_slug)
            .or_else(|| github_slug(&recipe.source.url))
            .map(|slug| format!("https://github.com/{slug}"));
        self.candidates.push(RawCandidate {
            ecosystem: self.ecosystem,
            upstream_name: recipe.name,
            upstream_url: self.upstream_url.into(),
            upstream_revision: self.upstream_revision.into(),
            upstream_ref: upstream_ref.into(),
            version,
            license,
            homepage,
            repo_url,
            repology_project: None,
            language: recipe.language,
            source_url: recipe.source.url,
            source_fallback: recipe.source.fallback,
            sha1: recipe.source.sha1,
            sha256: recipe.source.sha256,
            sha512: recipe.source.sha512,
            allow_unpinned: recipe.source.allow_unpinned,
            backend: recipe.backend.unwrap_or(Backend::Recipe),
            detect_backend,
            options: BTreeMap::new(),
            patches: Vec::new(),
            dependencies: recipe
                .dependencies
                .into_iter()
                .map(|upstream_name| RawDependency {
                    upstream_name,
                    req: VersionReq::STAR,
                    cfg: None,
                    features: Vec::new(),
                    optional: false,
                    default_features: true,
                })
                .collect(),
            features: BTreeMap::new(),
            faithfulness: 40,
        });
    }
}

pub(crate) fn read_recipe(path: &Path) -> Result<String, String> {
    let metadata = path
        .symlink_metadata()
        .map_err(|e| format!("read {}: {e}", path.display()))?;
    if !metadata.is_file() {
        return Err(format!("not a regular recipe file: {}", path.display()));
    }
    fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))
}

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
    pub fallback: Option<String>,
    pub sha1: Option<String>,
    pub sha256: Option<String>,
    pub sha512: Option<String>,
    pub allow_unpinned: bool,
}

impl Source {
    pub fn new(url: &str, hashes: [Option<&str>; 3], allow_unpinned: bool) -> Result<Self, String> {
        if url.starts_with("git+") {
            return Err("VCS source is not an upstream tarball".into());
        }
        let url = validate_source_url(url).ok_or("source is not a literal HTTP(S) URL")?;
        if !has_supported_archive_ext(&url) {
            return Err(format!("unsupported upstream archive format: {url}"));
        }
        let parsed = url::Url::parse(&url).map_err(|e| e.to_string())?;
        let host = parsed.host_str().ok_or("source URL has no host")?;
        if [
            "debian.org",
            "alpinelinux.org",
            "archlinux.org",
            "msys2.org",
            "anaconda.org",
        ]
        .iter()
        .any(|domain| {
            host == *domain || host.strip_suffix(domain).is_some_and(|s| s.ends_with('.'))
        }) {
            return Err("distro-hosted archive is not an upstream source".into());
        }
        let [sha1, sha256, sha512] = hashes;
        let sha1 = sha1.filter(|hash| is_hex(hash, 40));
        let sha256 = sha256.filter(|hash| is_hex(hash, 64));
        let sha512 = sha512.filter(|hash| is_hex(hash, 128));
        if sha1.is_none()
            && sha256.is_none()
            && sha512.is_none()
            && !(allow_unpinned && url.starts_with("https://"))
        {
            return Err("source lacks a valid SHA-1, SHA-256 or SHA-512 pin; unpinned sources require HTTPS".into());
        }
        Ok(Self {
            url,
            fallback: None,
            sha1: sha1.map(str::to_ascii_lowercase),
            sha256: sha256.map(str::to_ascii_lowercase),
            sha512: sha512.map(str::to_ascii_lowercase),
            allow_unpinned,
        })
    }
}

pub(crate) fn paired_source(sources: &[&str], hashes: [&[&str]; 3]) -> Result<Source, String> {
    for hashes in hashes {
        if !hashes.is_empty() && hashes.len() != sources.len() {
            return Err("source and hash list lengths differ".into());
        }
    }
    let mut archives = sources.iter().enumerate().filter_map(|(i, source)| {
        let url = source.split_once("::").map_or(*source, |(_, url)| url);
        archive_source(url).then_some((i, url))
    });
    let (i, url) = archives.next().ok_or("no supported upstream archive")?;
    if archives.next().is_some() {
        return Err("multiple source archives".into());
    }
    Source::new(url, hashes.map(|pins| pins.get(i).copied()), false)
}

pub(crate) fn archive_source(url: &str) -> bool {
    has_supported_archive_ext(url)
        || url.starts_with("git+")
        || url
            .split(['?', '#'])
            .next()
            .is_some_and(|path| path.ends_with(".tar.lz"))
}

pub(crate) fn reject_other_language(name: &str, tools: &BTreeSet<String>) -> Result<(), String> {
    if ["py3-", "python-", "perl-", "ruby-"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
        || ["cargo", "go", "python-build", "py3-gpep517", "golang"]
            .iter()
            .any(|tool| tools.contains(*tool))
    {
        return Err("recipe identifies a non-C/C++ package".into());
    }
    Ok(())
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
        ["source", "sha1sums", "sha256sums", "sha512sums"]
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
    let tools = dependency_names(vals("makedepends").iter().copied());
    reject_other_language(name, &tools)?;
    let source = paired_source(
        vals("source"),
        [vals("sha1sums"), vals("sha256sums"), vals("sha512sums")],
    )?;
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
