//! Read FreeBSD port metadata and distinfo without driving bsd.port.mk.

use std::{collections::BTreeMap, path::Path};

use dorn_index::Backend;

use crate::{
    archive::has_supported_archive_ext,
    model::{
        Ecosystem, QuarantineEntry, RawCandidate, github_slug, normalize_homepage, parse_semver,
        validate_https_url,
    },
    pkgsrc::{
        archive_from_site, assignment, dependency, described_language, distfile_pin,
        has_assignment, literal_component, package_dirs, read_metadata, regular_file,
    },
    spdx_norm::normalize_license,
};

pub fn scan_freebsd(
    root: &Path,
    upstream_url: &str,
    upstream_revision: &str,
    candidates: &mut Vec<RawCandidate>,
    quarantine: &mut Vec<QuarantineEntry>,
) -> Result<(), String> {
    // INDEX lacks both source URLs and raw distfile hashes.
    for directory in package_dirs(root)? {
        let path = directory.join("Makefile");
        if !regular_file(&path) {
            continue;
        }
        let fallback = directory.file_name().unwrap_or_default().to_string_lossy();
        let upstream_ref = path.strip_prefix(root).unwrap_or(&path).to_string_lossy();
        let text = read_metadata(&path).unwrap_or_default();
        let distinfo = read_metadata(&directory.join("distinfo"));
        let name = assignment(&text, "PORTNAME")
            .filter(|name| literal_component(name))
            .unwrap_or(fallback.as_ref());
        let version = assignment(&text, "DISTVERSION").or_else(|| assignment(&text, "PORTVERSION"));
        match convert(&text, distinfo.as_deref(), name, version) {
            Ok(mut candidate) => {
                candidate.upstream_url = upstream_url.into();
                candidate.upstream_ref = upstream_ref.into_owned();
                candidate.upstream_revision = upstream_revision.into();
                candidates.push(candidate);
            }
            Err((category, reason)) => quarantine.push(QuarantineEntry {
                ecosystem: Ecosystem::Freebsd,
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
    raw_version: Option<&str>,
) -> Result<RawCandidate, (&'static str, &'static str)> {
    let raw_version = raw_version.ok_or(("non_semver", "no literal DISTVERSION or PORTVERSION"))?;
    let version =
        parse_semver(raw_version).ok_or(("non_semver", "upstream version is not SemVer"))?;
    let uses: Vec<_> = assignment(text, "USES")
        .unwrap_or("")
        .split_whitespace()
        .collect();
    if uses.iter().any(|tool| {
        matches!(
            tool.split(':').next(),
            Some("cargo" | "go" | "perl5" | "gem" | "ruby" | "pyqt")
        )
    }) || has_assignment(text, "USE_PYTHON")
    {
        return Err((
            "unsupported_language",
            "port primarily uses a non-C/C++ build class",
        ));
    }
    let language = if uses.iter().any(|tool| tool.starts_with("compiler:c++")) {
        Some("cpp")
    } else {
        assignment(text, "COMMENT").and_then(described_language)
    }
    .ok_or((
        "unsupported_language",
        "port metadata does not identify C/C++",
    ))?;
    let uses_tool = |name| uses.iter().any(|tool| tool.split(':').next() == Some(name));
    let backend = match (
        uses_tool("cmake"),
        uses_tool("meson"),
        assignment(text, "GNU_CONFIGURE") == Some("yes"),
    ) {
        (true, false, false) => Backend::Cmake,
        (false, true, false) => Backend::Meson,
        (false, false, true) => Backend::Autotools,
        _ => {
            return Err((
                "unknown_backend",
                "port does not identify one supported native backend",
            ));
        }
    };
    let pin = distinfo.and_then(distfile_pin).ok_or((
        "missing_source",
        "distinfo lacks one supported archive with a SHA-256/SHA-512 pin",
    ))?;
    let expand = |field: &str| {
        field
            .replace("${PORTNAME}", name)
            .replace("${PORTVERSION}", raw_version)
            .replace("${DISTVERSION}", raw_version)
    };
    let mut repo_url = None;
    let url = if assignment(text, "USE_GITHUB") == Some("yes") {
        if ["GH_TUPLE", "GH_SUBDIR", "MASTER_SITES", "DISTFILES"]
            .iter()
            .any(|key| has_assignment(text, key))
        {
            return Err((
                "missing_source",
                "port uses custom or grouped GitHub distfiles",
            ));
        }
        let owner = expand(assignment(text, "GH_ACCOUNT").unwrap_or(name));
        let project = expand(assignment(text, "GH_PROJECT").unwrap_or(name));
        let prefix = assignment(text, "DISTVERSIONPREFIX").unwrap_or("");
        let suffix = assignment(text, "DISTVERSIONSUFFIX").unwrap_or("");
        let full = format!("{prefix}{raw_version}{suffix}");
        let tag = expand(assignment(text, "GH_TAGNAME").unwrap_or(&full));
        if ![owner.as_str(), &project, &tag, &full]
            .into_iter()
            .all(literal_component)
            || matches!(tag.as_str(), "main" | "master")
        {
            return Err((
                "missing_source",
                "GitHub archive identity is not literal and pinned",
            ));
        }
        let distname = if tag == full {
            format!("{owner}-{project}-{tag}_GH0.tar.gz")
        } else {
            format!("{owner}-{project}-{full}-{tag}_GH0.tar.gz")
        };
        if distname != pin.file {
            return Err((
                "missing_source",
                "GitHub archive does not match distinfo filename",
            ));
        }
        repo_url = Some(format!("https://github.com/{owner}/{project}"));
        format!("https://github.com/{owner}/{project}/archive/{tag}.tar.gz")
    } else {
        let sites = assignment(text, "MASTER_SITES")
            .ok_or(("missing_source", "no literal MASTER_SITES"))?;
        sites
            .split_whitespace()
            .filter_map(|site| archive_from_site(&expand(site), pin.file))
            .find(|url| validate_https_url(url).is_some())
            .ok_or((
                "missing_source",
                "no HTTPS MASTER_SITES matching distinfo archive",
            ))?
    };
    let source_url = validate_https_url(&url)
        .filter(|url| has_supported_archive_ext(url))
        .ok_or((
            "unsupported_archive",
            "distfile is not a supported HTTPS archive",
        ))?;
    let license = assignment(text, "LICENSE")
        .map(|license| match license {
            "APACHE20" => "Apache-2.0",
            "BSD2CLAUSE" => "BSD-2-Clause",
            "BSD3CLAUSE" => "BSD-3-Clause",
            "GPLv2" => "GPL-2.0-only",
            "GPLv2+" => "GPL-2.0-or-later",
            "GPLv3" => "GPL-3.0-only",
            "GPLv3+" => "GPL-3.0-or-later",
            "LGPL21" => "LGPL-2.1-only",
            "LGPL3" => "LGPL-3.0-only",
            other => other,
        })
        .and_then(normalize_license)
        .ok_or(("invalid_license", "no normalized SPDX license in Makefile"))?;

    Ok(RawCandidate {
        ecosystem: Ecosystem::Freebsd,
        upstream_name: name.into(),
        upstream_url: String::new(),
        upstream_ref: String::new(),
        upstream_revision: String::new(),
        version,
        license,
        homepage: assignment(text, "WWW").and_then(normalize_homepage),
        repo_url: repo_url
            .or_else(|| github_slug(&source_url).map(|slug| format!("https://github.com/{slug}"))),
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
        dependencies: ["LIB_DEPENDS", "RUN_DEPENDS"]
            .into_iter()
            .filter_map(|key| assignment(text, key))
            .flat_map(str::split_whitespace)
            .filter_map(|atom| {
                atom.split_once(':')?
                    .1
                    .split_once('/')
                    .map(|(_, name)| name)
            })
            .filter(|dep| literal_component(dep) && *dep != name)
            .map(dependency)
            .collect(),
        features: BTreeMap::new(),
        faithfulness: 50,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_distinfo_to_https_master_site() {
        let makefile = include_str!("../tests/fixtures/a2-freebsd.mk");
        let distinfo = include_str!("../tests/fixtures/a2-freebsd.distinfo");
        let candidate = convert(makefile, Some(distinfo), "tiny", Some("1.0")).unwrap();
        assert_eq!(
            candidate.source_url,
            "https://example.org/releases/1.0/tiny-1.0.tar.gz"
        );
        assert!(candidate.sha256.is_some());
        assert!(candidate.patches.is_empty());
        assert_eq!(candidate.dependencies[0].upstream_name, "dep");
        assert!(convert(makefile, None, "tiny", Some("1.0")).is_err());
    }
}
