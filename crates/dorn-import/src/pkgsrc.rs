//! Read literal pkgsrc Makefile metadata joined with upstream distinfo checksums.

use std::{collections::BTreeMap, fs, path::Path};

use dorn_core::VersionReq;
use dorn_index::Backend;

use crate::{
    archive::{archive_stem, has_supported_archive_ext},
    model::{
        Ecosystem, QuarantineEntry, RawCandidate, RawDependency, is_hex, normalize_homepage,
        parse_semver, validate_https_url,
    },
    spdx_norm::normalize_license,
};

pub fn scan_pkgsrc(
    root: &Path,
    upstream_url: &str,
    upstream_revision: &str,
    candidates: &mut Vec<RawCandidate>,
    quarantine: &mut Vec<QuarantineEntry>,
) -> Result<(), String> {
    for directory in package_dirs(root)? {
        let path = directory.join("Makefile");
        if !regular_file(&path) {
            continue;
        }
        let fallback = directory.file_name().unwrap_or_default().to_string_lossy();
        let upstream_ref = path.strip_prefix(root).unwrap_or(&path).to_string_lossy();
        let text = read_metadata(&path).unwrap_or_default();
        let distinfo = read_metadata(&directory.join("distinfo"));
        let distname = assignment(&text, "DISTNAME").unwrap_or("");
        let split = package_version(distname);
        let version = split.map(|(_, version)| version);
        let mut name = split.map_or(fallback.as_ref(), |(name, _)| name);
        if let Some(value) = assignment(&text, "PKGNAME") {
            name = value
                .strip_prefix("${DISTNAME:S/")
                .and_then(|value| value.strip_suffix("/}"))
                .and_then(|value| value.split_once('/'))
                .filter(|(from, to)| *from == name && literal_component(to))
                .map(|(_, to)| to)
                .or_else(|| package_version(value).map(|(name, _)| name))
                .unwrap_or(fallback.as_ref());
        }
        match convert(&text, distinfo.as_deref(), name, distname, version) {
            Ok(mut candidate) => {
                candidate.upstream_url = upstream_url.into();
                candidate.upstream_ref = upstream_ref.into_owned();
                candidate.upstream_revision = upstream_revision.into();
                candidates.push(candidate);
            }
            Err((category, reason)) => quarantine.push(QuarantineEntry {
                ecosystem: Ecosystem::Pkgsrc,
                upstream_name: name.into(),
                version: version.map(str::to_owned),
                upstream_ref: upstream_ref.into_owned(),
                category: category.into(),
                reason: reason.into(),
            }),
        }
    }
    Ok(())
}

fn convert(
    text: &str,
    distinfo: Option<&str>,
    name: &str,
    distname: &str,
    raw_version: Option<&str>,
) -> Result<RawCandidate, (&'static str, &'static str)> {
    let raw_version =
        raw_version.ok_or(("non_semver", "DISTNAME has no literal upstream version"))?;
    let version =
        parse_semver(raw_version).ok_or(("non_semver", "upstream version is not SemVer"))?;
    let lang = assignment(text, "USE_LANGUAGES").unwrap_or("");
    let languages: Vec<_> = lang.split_whitespace().collect();
    let language = if languages.iter().any(|lang| !matches!(*lang, "c" | "c++")) {
        return Err((
            "unsupported_language",
            "USE_LANGUAGES is not limited to C/C++",
        ));
    } else if languages.contains(&"c++") {
        "cpp"
    } else if languages.contains(&"c") {
        "c"
    } else {
        return Err(("unsupported_language", "no literal C/C++ USE_LANGUAGES"));
    };

    let backend = if includes(text).any(|path| path == "../../devel/cmake/build.mk")
        || assignment(text, "USE_CMAKE") == Some("yes")
    {
        Backend::Cmake
    } else if includes(text).any(|path| path == "../../devel/meson/build.mk") {
        Backend::Meson
    } else if assignment(text, "GNU_CONFIGURE") == Some("yes") {
        Backend::Autotools
    } else {
        return Err((
            "unknown_backend",
            "no supported static build backend in Makefile",
        ));
    };
    let pin = distinfo.and_then(distfile_pin).ok_or((
        "missing_source",
        "distinfo lacks one supported archive with a SHA-256/SHA-512 pin",
    ))?;
    if archive_stem(pin.file) != Some(distname) {
        return Err((
            "missing_source",
            "distinfo archive does not match literal DISTNAME",
        ));
    }
    let site = assignment(text, "MASTER_SITES")
        .and_then(|sites| sites.split_whitespace().next())
        .ok_or(("missing_source", "no literal MASTER_SITES"))?;
    let mut repo_url = None;
    let url = if let Some(owner) = site
        .strip_prefix("${MASTER_SITE_GITHUB:=")
        .and_then(|value| value.strip_suffix("/}"))
    {
        if ["GITHUB_SUBMODULES", "GITHUB_RELEASE", "GITHUB_TYPE"]
            .iter()
            .any(|key| has_assignment(text, key))
        {
            return Err((
                "missing_source",
                "GitHub release, custom type or submodule source not supported",
            ));
        }
        let project = assignment(text, "GITHUB_PROJECT").unwrap_or(name);
        let tag = assignment(text, "GITHUB_TAG")
            .unwrap_or(raw_version)
            .replace("${PKGVERSION_NOREV}", raw_version);
        if ![owner, project, &tag].into_iter().all(literal_component)
            || matches!(tag.as_str(), "main" | "master")
        {
            return Err((
                "missing_source",
                "GitHub archive identity is not literal and pinned",
            ));
        }
        let repo = format!("https://github.com/{owner}/{project}");
        let suffix = &pin.file[distname.len()..];
        let url = format!("{repo}/archive/{tag}{suffix}");
        repo_url = Some(repo);
        url
    } else {
        archive_from_site(site, pin.file).ok_or((
            "missing_source",
            "cannot pair HTTPS MASTER_SITES with distinfo archive",
        ))?
    };
    let source_url = validate_https_url(&url)
        .filter(|url| has_supported_archive_ext(url))
        .ok_or((
            "unsupported_archive",
            "distfile is not a supported HTTPS archive",
        ))?;
    let license = assignment(text, "LICENSE")
        .map(|license| {
            license
                .replace("modified-bsd", "BSD-3-Clause")
                .replace("gnu-gpl-v2", "GPL-2.0-only")
                .replace("apache-2.0", "Apache-2.0")
        })
        .as_deref()
        .and_then(normalize_license)
        .ok_or(("invalid_license", "no normalized SPDX license in Makefile"))?;

    Ok(RawCandidate {
        ecosystem: Ecosystem::Pkgsrc,
        upstream_name: name.into(),
        upstream_url: String::new(),
        upstream_ref: String::new(),
        upstream_revision: String::new(),
        version,
        license,
        homepage: assignment(text, "HOMEPAGE").and_then(normalize_homepage),
        repo_url,
        repology_project: None,
        language: Some(language.into()),
        source_url,
        source_fallback: None,
        sha256: pin.sha256,
        sha512: pin.sha512,
        sha1: None,
        allow_unpinned: false,
        backend,
        detect_backend: false,
        options: BTreeMap::new(),
        patches: Vec::new(),
        dependencies: includes(text)
            .filter_map(|path| path.strip_suffix("/buildlink3.mk")?.rsplit('/').next())
            .filter(|dep| literal_component(dep) && *dep != name)
            .map(dependency)
            .collect(),
        features: BTreeMap::new(),
        faithfulness: 50,
    })
}

pub(crate) fn package_dirs(root: &Path) -> Result<Vec<std::path::PathBuf>, String> {
    package_paths(root, true)
}

pub(crate) fn package_paths(
    root: &Path,
    directories: bool,
) -> Result<Vec<std::path::PathBuf>, String> {
    let children = |path: &Path, directories: bool| -> Result<Vec<_>, String> {
        let mut children: Vec<_> = fs::read_dir(path)
            .map_err(|e| format!("read {}: {e}", path.display()))?
            .filter_map(Result::ok)
            .filter(|entry| {
                entry.file_type().is_ok_and(|kind| {
                    if directories {
                        kind.is_dir()
                    } else {
                        kind.is_file()
                    }
                })
            })
            .map(|entry| entry.path())
            .collect();
        children.sort();
        Ok(children)
    };
    let mut packages = Vec::new();
    for category in children(root, true)? {
        packages.extend(children(&category, directories)?);
    }
    Ok(packages)
}

pub(crate) fn regular_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file())
}

pub(crate) fn read_metadata(path: &Path) -> Option<String> {
    if !regular_file(path) {
        return None;
    }
    Some(
        fs::read_to_string(path)
            .ok()?
            .replace("\\\r\n", " ")
            .replace("\\\n", " "),
    )
}

pub(crate) fn literal_component(value: &str) -> bool {
    !value.is_empty()
        && !matches!(value, "." | "..")
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
}

pub(crate) fn package_version(value: &str) -> Option<(&str, &str)> {
    let (name, version) = value.rsplit_once('-')?;
    (literal_component(name) && parse_semver(version).is_some()).then_some((name, version))
}

pub(crate) fn described_language(description: &str) -> Option<&'static str> {
    let description = description.to_ascii_lowercase();
    let words: Vec<_> = description
        .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '+')
        .filter(|word| !word.is_empty())
        .collect();
    if words.contains(&"c++") {
        Some("cpp")
    } else if words.windows(2).any(|pair| {
        matches!(
            pair,
            ["c", "library" | "libraries" | "compiler" | "implementation"]
        )
    }) || words
        .windows(3)
        .any(|triple| triple == ["written", "in", "c"])
    {
        Some("c")
    } else {
        None
    }
}

pub(crate) fn dependency(name: &str) -> RawDependency {
    RawDependency {
        upstream_name: name.into(),
        req: VersionReq::STAR,
        cfg: None,
        features: Vec::new(),
        optional: false,
        default_features: true,
    }
}

pub(crate) fn archive_from_site(site: &str, file: &str) -> Option<String> {
    if site.contains(['$', '{', '}', '(', ')']) {
        return None;
    }
    if let Some(url) = site.strip_prefix('-') {
        (url.rsplit('/').next()? == file).then(|| url.to_owned())
    } else {
        site.ends_with('/').then(|| format!("{site}{file}"))
    }
}

pub(crate) fn assignment<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let mut entries = assignments(text, key);
    let (operator, value, depth) = entries.next()?;
    (operator.is_empty() && depth == 0 && entries.next().is_none()).then_some(value)
}

pub(crate) fn has_assignment(text: &str, key: &str) -> bool {
    assignments(text, key).next().is_some()
}

fn assignments<'a>(text: &'a str, key: &str) -> impl Iterator<Item = (&'a str, &'a str, u32)> {
    let mut depth = 0u32;
    text.lines().filter_map(move |line| {
        if line.starts_with('\t') {
            return None;
        }
        let line = line.split('#').next()?.trim();
        if let Some(directive) = line.strip_prefix('.').map(str::trim_start) {
            if directive.starts_with("if") || directive.starts_with("for ") {
                depth += 1;
            } else if directive.starts_with("endif") || directive.starts_with("endfor") {
                depth = depth.saturating_sub(1);
            }
        }
        let (lhs, rhs) = line.split_once('=')?;
        let lhs = lhs.trim_end();
        let operator = lhs.strip_prefix(key)?.trim_start();
        (operator.is_empty() || matches!(operator, "+" | "?" | ":" | "!")).then_some((
            operator,
            rhs.trim(),
            depth,
        ))
    })
}

fn includes(text: &str) -> impl Iterator<Item = &str> {
    text.lines().filter_map(|line| {
        line.strip_prefix(".include ")?
            .trim()
            .strip_prefix('"')?
            .split('"')
            .next()
    })
}

pub(crate) struct DistfilePin<'a> {
    pub file: &'a str,
    pub sha256: Option<String>,
    pub sha512: Option<String>,
}

pub(crate) fn distfile_pin(text: &str) -> Option<DistfilePin<'_>> {
    let mut pin = DistfilePin {
        file: "",
        sha256: None,
        sha512: None,
    };
    for line in text.lines() {
        let Some((key, tail)) = line.split_once(" (") else {
            continue;
        };
        let Some((file, hash)) = tail.split_once(") = ") else {
            continue;
        };
        if file.starts_with("patch-") || file.ends_with(".patch") || file.ends_with(".diff") {
            continue;
        }
        if !literal_component(file)
            || !has_supported_archive_ext(file)
            || (!pin.file.is_empty() && pin.file != file)
        {
            return None;
        }
        pin.file = file;
        match key {
            "SHA256" if is_hex(hash, 64) && pin.sha256.is_none() => {
                pin.sha256 = Some(hash.to_ascii_lowercase())
            }
            "SHA512" if is_hex(hash, 128) && pin.sha512.is_none() => {
                pin.sha512 = Some(hash.to_ascii_lowercase())
            }
            "SHA256" | "SHA512" => return None,
            _ => {}
        }
    }
    (pin.sha256.is_some() || pin.sha512.is_some()).then_some(pin)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_pkgsrc_github_archive_and_distinfo() {
        let makefile = include_str!("../tests/fixtures/a2-pkgsrc.mk");
        let distinfo = include_str!("../tests/fixtures/a2-pkgsrc.distinfo");
        let candidate = convert(makefile, Some(distinfo), "tiny", "tiny-1.0", Some("1.0")).unwrap();
        assert_eq!(
            candidate.source_url,
            "https://github.com/example/tiny/archive/v1.0.tar.gz"
        );
        assert!(candidate.sha256.is_none());
        assert!(candidate.sha512.is_some());
        assert_eq!(candidate.dependencies[0].upstream_name, "dep");
        for suffix in [".tar.xz", ".tar.bz2", ".tar.zst"] {
            let distinfo = distinfo.replace(".tar.gz", suffix);
            let candidate =
                convert(makefile, Some(&distinfo), "tiny", "tiny-1.0", Some("1.0")).unwrap();
            assert_eq!(
                candidate.source_url,
                format!("https://github.com/example/tiny/archive/v1.0{suffix}")
            );
        }
        assert!(
            convert(
                makefile,
                Some("BLAKE2s (tiny-1.0.tar.gz) = ignored"),
                "tiny",
                "tiny-1.0",
                Some("1.0")
            )
            .is_err()
        );
    }
}
