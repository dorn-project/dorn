//! Read literal source metadata from a MacPorts snapshot without evaluating Tcl.

use std::{collections::BTreeMap, path::Path};

use dorn_index::Backend;

use crate::{
    archive::has_supported_archive_ext,
    model::{
        Ecosystem, QuarantineEntry, RawCandidate, is_hex, normalize_homepage, parse_semver,
        validate_https_url,
    },
    pkgsrc::{
        archive_from_site, dependency, described_language, literal_component, package_dirs,
        read_metadata, regular_file,
    },
    spdx_norm::normalize_license,
};

pub fn scan_macports(
    root: &Path,
    upstream_url: &str,
    upstream_revision: &str,
    candidates: &mut Vec<RawCandidate>,
    quarantine: &mut Vec<QuarantineEntry>,
) -> Result<(), String> {
    // PortIndex and the public ports API do not export the distfile pin.
    for directory in package_dirs(root)? {
        let path = directory.join("Portfile");
        if !regular_file(&path) {
            continue;
        }
        let fallback = directory.file_name().unwrap_or_default().to_string_lossy();
        let upstream_ref = path.strip_prefix(root).unwrap_or(&path).to_string_lossy();
        let text = read_metadata(&path).unwrap_or_default();
        let github: Vec<_> = scalar(&text, "github.setup")
            .unwrap_or("")
            .split_whitespace()
            .collect();
        let name = scalar(&text, "name")
            .or_else(|| github.get(1).copied())
            .filter(|name| literal_component(name))
            .unwrap_or(fallback.as_ref());
        let version = scalar(&text, "version").or_else(|| github.get(2).copied());
        match convert(&text, name, version, &github) {
            Ok(mut candidate) => {
                candidate.upstream_url = upstream_url.into();
                candidate.upstream_ref = upstream_ref.into_owned();
                candidate.upstream_revision = upstream_revision.into();
                candidates.push(candidate);
            }
            Err((category, reason)) => quarantine.push(QuarantineEntry {
                ecosystem: Ecosystem::Macports,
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
    name: &str,
    raw_version: Option<&str>,
    github: &[&str],
) -> Result<RawCandidate, (&'static str, &'static str)> {
    let version = raw_version
        .and_then(parse_semver)
        .ok_or(("non_semver", "no literal upstream version"))?;
    let raw_version = raw_version.unwrap_or_default();
    let groups: Vec<_> = fields(text, "PortGroup")
        .filter(|(top_level, _)| *top_level)
        .filter_map(|(_, value)| value.split_whitespace().next())
        .collect();
    if groups.iter().any(|group| {
        matches!(
            *group,
            "python" | "perl5" | "ruby" | "golang" | "cargo" | "java" | "haskell_stack"
        )
    }) {
        return Err(("unsupported_language", "port uses a non-C/C++ PortGroup"));
    }
    let language = if scalar(text, "compiler.cxx_standard").is_some() {
        Some("cpp")
    } else if scalar(text, "compiler.c_standard").is_some() {
        Some("c")
    } else {
        scalar(text, "description").and_then(described_language)
    }
    .ok_or((
        "unsupported_language",
        "port metadata does not identify C/C++",
    ))?;
    let backend = match (
        groups.contains(&"cmake"),
        groups.contains(&"meson"),
        scalar(text, "use_autoreconf") == Some("yes")
            || scalar(text, "use_autoconf") == Some("yes"),
    ) {
        (true, false, false) => Backend::Cmake,
        (false, true, false) => Backend::Meson,
        (false, false, true) => Backend::Autotools,
        _ => {
            return Err((
                "unknown_backend",
                "port lacks one supported static native backend",
            ));
        }
    };
    if [
        "git.url",
        "distfiles",
        "distfiles-append",
        "fetch.type",
        "checksums-append",
        "extract.suffix",
        "use_bzip2",
        "use_xz",
        "use_lzip",
        "use_zip",
    ]
    .iter()
    .any(|key| fields(text, key).next().is_some())
    {
        return Err((
            "missing_source",
            "port uses custom distfile or extraction settings",
        ));
    }
    let checksum =
        scalar(text, "checksums")
            .and_then(|line| {
                let terms: Vec<_> = line.split_whitespace().collect();
                if terms.len() % 2 != 0
                    || terms.as_chunks::<2>().0.iter().any(|pair| {
                        !matches!(pair[0], "rmd160" | "sha1" | "sha256" | "size" | "md5")
                    })
                {
                    return None;
                }
                let mut hashes = terms
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .filter(|pair| pair[0] == "sha256");
                let hash = hashes.next()?[1];
                (hashes.next().is_none() && is_hex(hash, 64)).then_some(hash)
            })
            .ok_or((
                "missing_source",
                "checksums does not pin one default distfile with SHA-256",
            ))?;
    let mut repo_url = None;
    let homepage = scalar(text, "homepage").and_then(normalize_homepage);
    let url = if groups.contains(&"github") {
        if scalar(text, "github.tarball_from") != Some("archive")
            || [
                "master_sites",
                "git.branch",
                "distname",
                "github.project",
                "github.version",
            ]
            .iter()
            .any(|key| fields(text, key).next().is_some())
        {
            return Err(("missing_source", "GitHub source is not a default archive"));
        }
        let (owner, project, source_version, prefix) = match github {
            [owner, project, version] => (*owner, *project, *version, ""),
            [owner, project, version, prefix] => (*owner, *project, *version, *prefix),
            _ => {
                return Err((
                    "missing_source",
                    "github.setup is not a literal package tuple",
                ));
            }
        };
        let tag = format!("{prefix}{source_version}");
        if source_version != raw_version
            || ![owner, project, &tag].into_iter().all(literal_component)
        {
            return Err((
                "missing_source",
                "GitHub source does not match the literal version",
            ));
        }
        let repo = format!("https://github.com/{owner}/{project}");
        let url = format!("{repo}/archive/{tag}.tar.gz");
        repo_url = Some(repo);
        url
    } else {
        let expand = |token: &str| {
            token
                .replace("${name}", name)
                .replace("${version}", raw_version)
        };
        let distname =
            scalar(text, "distname").map_or_else(|| format!("{name}-{raw_version}"), expand);
        if !literal_component(&distname)
            || fields(text, "distname").next().is_some() && scalar(text, "distname").is_none()
        {
            return Err(("missing_source", "distname is not literal"));
        }
        let site = scalar(text, "master_sites")
            .and_then(|sites| sites.split_whitespace().next())
            .map(expand)
            .map(|site| {
                homepage.as_deref().map_or_else(
                    || site.clone(),
                    |homepage| site.replace("${homepage}", homepage),
                )
            })
            .ok_or(("missing_source", "no literal master_sites"))?;
        archive_from_site(&site, &format!("{distname}.tar.gz")).ok_or((
            "missing_source",
            "cannot pair master_sites with default distfile",
        ))?
    };
    let source_url = validate_https_url(&url)
        .filter(|url| has_supported_archive_ext(url))
        .ok_or((
            "unsupported_archive",
            "distfile is not a supported HTTPS archive",
        ))?;
    let license = scalar(text, "license")
        .map(|license| match license {
            "Apache-2" => "Apache-2.0",
            "BSD" => "BSD-3-Clause",
            "GPL-2" => "GPL-2.0-only",
            "GPL-2+" => "GPL-2.0-or-later",
            "GPL-3" => "GPL-3.0-only",
            "GPL-3+" => "GPL-3.0-or-later",
            "LGPL-2.1" => "LGPL-2.1-only",
            "LGPL-2.1+" => "LGPL-2.1-or-later",
            "zlib" => "Zlib",
            other => other,
        })
        .and_then(normalize_license)
        .ok_or(("invalid_license", "port has no normalized SPDX license"))?;

    Ok(RawCandidate {
        ecosystem: Ecosystem::Macports,
        upstream_name: name.into(),
        upstream_url: String::new(),
        upstream_ref: String::new(),
        upstream_revision: String::new(),
        version,
        license,
        homepage: homepage.or_else(|| repo_url.clone()),
        repo_url,
        repology_project: None,
        language: Some(language.into()),
        source_url,
        source_fallback: None,
        sha256: Some(checksum.to_ascii_lowercase()),
        sha512: None,
        sha1: None,
        allow_unpinned: false,
        backend,
        detect_backend: false,
        options: BTreeMap::new(),
        patches: Vec::new(),
        dependencies: [
            "depends_lib",
            "depends_lib-append",
            "depends_run",
            "depends_run-append",
        ]
        .into_iter()
        .flat_map(|key| fields(text, key))
        .filter(|(top_level, _)| *top_level)
        .flat_map(|(_, values)| values.split_whitespace())
        .filter_map(|value| value.rsplit_once(':').map(|(_, port)| port))
        .filter(|dep| literal_component(dep) && *dep != name)
        .map(dependency)
        .collect(),
        features: BTreeMap::new(),
        faithfulness: 50,
    })
}

fn fields<'a>(text: &'a str, key: &str) -> impl Iterator<Item = (bool, &'a str)> {
    text.lines().filter_map(move |line| {
        let trimmed = line.trim_start();
        let value = trimmed.strip_prefix(key)?;
        if !value.starts_with(char::is_whitespace) {
            return None;
        }
        Some((line == trimmed, value.trim()))
    })
}

fn scalar<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let mut fields = fields(text, key);
    let (top_level, value) = fields.next()?;
    (top_level && fields.next().is_none()).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_literal_github_archive_not_conditional_checksum() {
        let text = read_metadata(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/a2-macports.Portfile"),
        )
        .unwrap();
        let candidate =
            convert(&text, "tiny", Some("1.0"), &["example", "tiny", "1.0", "v"]).unwrap();
        assert_eq!(
            candidate.source_url,
            "https://github.com/example/tiny/archive/v1.0.tar.gz"
        );
        assert!(candidate.sha256.is_some());
        assert_eq!(candidate.dependencies[0].upstream_name, "dep");
        assert!(
            convert(
                &format!("{text}\n    checksums sha256 dynamic"),
                "tiny",
                Some("1.0"),
                &["example", "tiny", "1.0", "v"]
            )
            .is_err()
        );
    }
}
