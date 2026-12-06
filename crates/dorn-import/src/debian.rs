//! Static reader for Debian Sources and debian/watch metadata.

use std::{collections::BTreeMap, fmt::Write as _, fs, path::Path};

use dorn_index::Backend;

use crate::{
    arch::{
        Recipe, Scan, Source, archive_source, dependency_names, read_recipe, reject_other_language,
        tool_backend,
    },
    model::{Ecosystem, QuarantineEntry, RawCandidate},
};

/// Scan a pinned, decompressed Debian `Sources` index at the snapshot root.
/// Materialize each package's `debian/watch` and optionally `copyright` and `rules`
/// under `metadata/<Package>/<Version>/debian/`, with `:` replaced by `_` in the index version.
pub fn scan_debian(
    root: &Path,
    upstream_url: &str,
    upstream_revision: &str,
    candidates: &mut Vec<RawCandidate>,
    quarantine: &mut Vec<QuarantineEntry>,
) -> Result<(), String> {
    let root = fs::canonicalize(root).map_err(|e| format!("resolve {}: {e}", root.display()))?;
    let sources = read_recipe(&root.join("Sources"))?.replace("\r\n", "\n");
    let mut scan = Scan::new(
        &root,
        Ecosystem::Debian,
        upstream_url,
        upstream_revision,
        candidates,
        quarantine,
    );
    for (i, stanza) in sources
        .split("\n\n")
        .filter(|s| !s.trim().is_empty())
        .enumerate()
    {
        let fields = control(stanza);
        let get = |key| fields.as_ref().ok()?.get(key).map(String::as_str);
        let name = get("Package")
            .or_else(|| get("Source"))
            .unwrap_or("<unknown>");
        let reference = if name == "<unknown>" {
            format!("Sources#{}", i + 1)
        } else {
            format!("Sources#package={name}")
        };
        let version = get("Version");
        let recipe = (|| {
            fields.as_ref().map_err(Clone::clone)?;
            let version = version.ok_or("missing Debian source version")?;
            let component = |s: &str| {
                s.starts_with(|c: char| c.is_ascii_alphanumeric())
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b":.+-~".contains(&b))
            };
            if !component(name) || !component(version) {
                return Err("invalid Debian package or version path component".into());
            }
            let metadata = root
                .join("metadata")
                .join(name)
                .join(version.replace(':', "_"))
                .join("debian");
            let metadata = fs::canonicalize(&metadata)
                .map_err(|e| format!("resolve Debian metadata {}: {e}", metadata.display()))?;
            if !metadata.starts_with(&root) {
                return Err("Debian metadata escapes snapshot root".into());
            }
            let watch = read_recipe(&metadata.join("watch"))?;
            let optional = |file| {
                let path = metadata.join(file);
                match path.symlink_metadata() {
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
                    _ => read_recipe(&path),
                }
            };
            parse_debian(stanza, &watch, &optional("copyright")?, &optional("rules")?)
        })();
        scan.push(&reference, name, version, recipe);
    }
    Ok(())
}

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
    let (debian_version, _) = version
        .rsplit_once('-')
        .ok_or("Debian native source has no upstream orig archive")?;
    let version = debian_version
        .split_once("+really")
        .map_or(debian_version, |(_, version)| version);
    let version = ["+dfsg", ".dfsg", "~dfsg", "+ds", ".ds", "~ds", "+repack"]
        .iter()
        .fold(version, |version, marker| {
            version.split_once(marker).map_or(version, |(v, _)| v)
        });
    let repacked = version != debian_version;
    let archive_prefix = format!("{name}_{debian_version}.orig.tar.");
    let mut orig = None;
    let component_prefix = format!("{name}_{debian_version}.orig-");
    for line in get("Checksums-Sha256")
        .unwrap_or("")
        .lines()
        .filter(|line| !line.trim().is_empty())
    {
        let fields: Vec<_> = line.split_whitespace().collect();
        let [hash, _, file] = fields.as_slice() else {
            return Err("invalid Debian Checksums-Sha256 record".into());
        };
        if file.ends_with(".asc") {
            continue;
        }
        if file.starts_with(&component_prefix) && file.contains(".tar.") {
            return Err("multiple Debian orig archive components".into());
        }
        if file.starts_with(&archive_prefix) && orig.replace(*hash).is_some() {
            return Err("multiple Debian orig archive pins".into());
        }
    }
    let pin = orig.ok_or("missing Debian orig archive SHA-256")?;
    let (url, fallback) = watch_url(watch, version)?;
    let mut source = Source::new(&url, [None, (!repacked).then_some(pin), None], repacked)?;
    if !repacked {
        source.fallback = fallback;
    }
    let deps = dependency_names(
        get("Build-Depends")
            .unwrap_or("")
            .split(',')
            .filter_map(|dep| {
                let dep = dep.trim();
                let (name, qualifiers) = match dep.split_once('(') {
                    Some((name, constraint)) => (name, constraint.split_once(')')?.1),
                    None => (dep, ""),
                };
                (!(name.contains(['|', '[', '<']) || qualifiers.contains(['|', '[', '<'])))
                    .then_some(name.trim_end().split(':').next()?)
            }),
    );
    reject_other_language(name, &deps)?;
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
        source,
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

fn watch_url(watch: &str, version: &str) -> Result<(String, Option<String>), String> {
    // shortcut: literal versioned URLs and legacy GitHub tag pages only, extend with a static uscan resolver.
    let mut words = watch
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .flat_map(str::split_whitespace);
    let http = |word: &str| word.starts_with("https://") || word.starts_with("http://");
    let url = words
        .find(|word| http(word))
        .ok_or("no HTTP(S) URL in Debian watch")?;
    let pattern = words.next().unwrap_or_default();
    if http(pattern) || words.any(http) {
        return Err("multiple HTTP(S) URLs in Debian watch".into());
    }
    if archive_source(url)
        && url::Url::parse(url).is_ok_and(|parsed| {
            let path = parsed
                .path()
                .strip_suffix("/download")
                .unwrap_or(parsed.path());
            path.rsplit('/')
                .next()
                .is_some_and(|filename| filename.contains(version))
        })
    {
        return Ok((url.into(), None));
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
        let archive = |prefix| {
            format!("https://github.com/{repo}/archive/refs/tags/{prefix}{version}.tar.gz")
        };
        if pattern.starts_with("v?(") || pattern.contains("/v?(") {
            return Ok((archive("v"), Some(archive(""))));
        }
        if pattern.starts_with("v(") || pattern.contains("/v(") {
            return Ok((archive("v"), None));
        }
    }
    Err("cannot resolve a versioned upstream archive from Debian watch".into())
}
