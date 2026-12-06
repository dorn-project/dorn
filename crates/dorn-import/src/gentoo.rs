//! Join published Gentoo md5-cache metadata with Manifest DIST SHA-512 hashes.

use std::{collections::BTreeMap, path::Path};

use dorn_index::Backend;

use crate::{
    archive::has_supported_archive_ext,
    model::{
        Ecosystem, QuarantineEntry, RawCandidate, github_slug, is_hex, normalize_homepage,
        parse_semver, validate_https_url,
    },
    pkgsrc::{
        dependency, described_language, literal_component, package_paths, package_version,
        read_metadata,
    },
    spdx_norm::normalize_license,
};

pub fn scan_gentoo(
    root: &Path,
    upstream_url: &str,
    upstream_revision: &str,
    candidates: &mut Vec<RawCandidate>,
    quarantine: &mut Vec<QuarantineEntry>,
) -> Result<(), String> {
    let cache = root.join("metadata/md5-cache");
    for path in package_paths(&cache, false)? {
        let Some(text) = read_metadata(&path) else {
            continue;
        };
        let ebuild = path.file_name().unwrap_or_default().to_string_lossy();
        let category = path
            .parent()
            .and_then(Path::file_name)
            .unwrap_or_default()
            .to_string_lossy();
        let upstream_ref = format!("metadata/md5-cache/{category}/{ebuild}");
        let pv = ebuild
            .rsplit_once("-r")
            .filter(|(_, rev)| !rev.is_empty() && rev.bytes().all(|b| b.is_ascii_digit()))
            .map_or(ebuild.as_ref(), |(base, _)| base);
        let (name, version) =
            package_version(pv).map_or((pv, None), |(name, version)| (name, Some(version)));
        let meta: BTreeMap<_, _> = text
            .lines()
            .filter_map(|line| line.split_once('='))
            .collect();
        let manifest = version
            .and_then(|_| read_metadata(&root.join(category.as_ref()).join(name).join("Manifest")));
        match convert(&meta, manifest.as_deref(), version) {
            Ok(mut candidate) => {
                candidate.upstream_name = name.into();
                candidate.upstream_url = upstream_url.into();
                candidate.upstream_ref = upstream_ref;
                candidate.upstream_revision = upstream_revision.into();
                candidates.push(candidate);
            }
            Err((kind, reason)) => quarantine.push(QuarantineEntry {
                ecosystem: Ecosystem::Gentoo,
                upstream_name: name.into(),
                version: version.map(str::to_owned),
                upstream_ref,
                category: kind.into(),
                reason: reason.into(),
            }),
        }
    }
    Ok(())
}

fn convert(
    meta: &BTreeMap<&str, &str>,
    manifest: Option<&str>,
    raw_version: Option<&str>,
) -> Result<RawCandidate, (&'static str, &'static str)> {
    let version = raw_version
        .and_then(parse_semver)
        .ok_or(("non_semver", "ebuild has no supported upstream version"))?;
    if meta
        .get("KEYWORDS")
        .is_none_or(|keywords| keywords.is_empty())
    {
        return Err(("unsupported_release", "ebuild has no release keywords"));
    }
    let inherits: Vec<_> = meta
        .get("INHERIT")
        .unwrap_or(&"")
        .split_whitespace()
        .collect();
    if inherits.iter().any(|class| {
        matches!(
            *class,
            "cargo" | "go-module" | "distutils-r1" | "perl-module" | "ruby-fakegem" | "java-pkg-2"
        )
    }) {
        return Err((
            "unsupported_language",
            "ebuild uses a non-C/C++ build class",
        ));
    }
    let language = meta
        .get("DESCRIPTION")
        .and_then(|description| described_language(description))
        .ok_or((
            "unsupported_language",
            "ebuild description does not identify C/C++",
        ))?;
    let backend = match (
        inherits
            .iter()
            .any(|class| matches!(*class, "cmake" | "cmake-multilib")),
        inherits
            .iter()
            .any(|class| matches!(*class, "meson" | "meson-multilib")),
        inherits.contains(&"autotools"),
    ) {
        (true, false, false) => Backend::Cmake,
        (false, true, false) => Backend::Meson,
        (false, false, true) => Backend::Autotools,
        _ => {
            return Err((
                "unknown_backend",
                "ebuild does not identify one C/C++ build class",
            ));
        }
    };

    let words: Vec<_> = meta
        .get("SRC_URI")
        .unwrap_or(&"")
        .split_whitespace()
        .collect();
    let (url, distfile) = match words.as_slice() {
        [url] => (
            *url,
            url.split('?')
                .next()
                .and_then(|url| url.rsplit('/').next())
                .unwrap_or(""),
        ),
        [url, "->", distfile] => (*url, *distfile),
        _ => {
            return Err((
                "missing_source",
                "SRC_URI does not identify one unconditional distfile",
            ));
        }
    };
    let source_url = validate_https_url(url)
        .filter(|url| has_supported_archive_ext(url) && !url.contains(['$', '{', '}']))
        .ok_or((
            "unsupported_archive",
            "SRC_URI is not a supported HTTPS archive",
        ))?;
    let sha512 = manifest
        .filter(|_| literal_component(distfile))
        .and_then(|text| manifest_sha512(text, distfile))
        .ok_or((
            "missing_source",
            "Manifest has no matching DIST SHA-512 checksum",
        ))?;

    let license = meta
        .get("LICENSE")
        .map(|license| match *license {
            "BSD-2" => "BSD-2-Clause",
            "BSD" => "BSD-3-Clause",
            "GPL-2" => "GPL-2.0-only",
            "GPL-3" => "GPL-3.0-only",
            "LGPL-2.1" => "LGPL-2.1-only",
            "LGPL-3" => "LGPL-3.0-only",
            "ZLIB" => "Zlib",
            other => other,
        })
        .and_then(normalize_license)
        .ok_or((
            "invalid_license",
            "Gentoo LICENSE is not an unambiguous SPDX license",
        ))?;
    Ok(RawCandidate {
        ecosystem: Ecosystem::Gentoo,
        upstream_name: String::new(),
        upstream_url: String::new(),
        upstream_ref: String::new(),
        upstream_revision: String::new(),
        version,
        license,
        homepage: meta
            .get("HOMEPAGE")
            .and_then(|value| value.split_whitespace().find_map(normalize_homepage)),
        repo_url: github_slug(&source_url).map(|slug| format!("https://github.com/{slug}")),
        repology_project: None,
        language: Some(language.into()),
        source_url,
        source_fallback: None,
        sha256: None,
        sha512: Some(sha512),
        sha1: None,
        allow_unpinned: false,
        backend,
        detect_backend: false,
        options: BTreeMap::new(),
        patches: Vec::new(),
        dependencies: runtime_dependencies(meta.get("RDEPEND").copied().unwrap_or(""))
            .map(dependency)
            .collect(),
        features: BTreeMap::new(),
        faithfulness: 55,
    })
}

fn manifest_sha512(text: &str, filename: &str) -> Option<String> {
    let mut found = None;
    for line in text.lines() {
        let mut words = line.split_whitespace();
        if words.next() != Some("DIST") || words.next() != Some(filename) {
            continue;
        }
        words.next()?.parse::<u64>().ok()?;
        while let Some(key) = words.next() {
            let value = words.next()?;
            if key == "SHA512" {
                if found.is_some() || !is_hex(value, 128) {
                    return None;
                }
                found = Some(value.to_ascii_lowercase());
            }
        }
    }
    found
}

fn runtime_dependencies(expression: &str) -> impl Iterator<Item = &str> {
    let mut depth = 0u32;
    expression.split_whitespace().filter_map(move |word| {
        if word == "(" {
            depth += 1;
        } else if word == ")" {
            depth = depth.saturating_sub(1);
        }
        if depth != 0 || word.starts_with('!') {
            return None;
        }
        let atom = word.trim_start_matches(['<', '>', '=', '~']);
        let atom = atom.split([':', '[']).next()?.trim_end_matches('*');
        let (category, package) = atom.split_once('/')?;
        let package = if word.starts_with(['<', '>', '=', '~']) {
            let pv = package
                .rsplit_once("-r")
                .filter(|(_, rev)| !rev.is_empty() && rev.bytes().all(|b| b.is_ascii_digit()))
                .map_or(package, |(pv, _)| pv);
            package_version(pv)?.0
        } else {
            package
        };
        if !literal_component(category) || !literal_component(package) {
            return None;
        }
        Some(package)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renamed_distfile_uses_only_manifest_sha512() {
        let meta = include_str!("../tests/fixtures/a2-gentoo.cache")
            .lines()
            .filter_map(|line| line.split_once('='))
            .collect();
        let manifest = include_str!("../tests/fixtures/a2-gentoo.Manifest");
        let candidate = convert(&meta, Some(manifest), Some("1.0")).unwrap();
        assert!(candidate.sha256.is_none());
        assert!(candidate.sha512.is_some());
        assert!(candidate.source_url.ends_with("/v1.0.tar.gz"));
        assert_eq!(candidate.dependencies.len(), 1);
        assert_eq!(candidate.dependencies[0].upstream_name, "dep");
        assert!(manifest_sha512(manifest, "v1.0.tar.gz").is_none());
    }
}
