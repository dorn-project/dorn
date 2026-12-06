//! Import metadata from Homebrew's published formula API, never from bottles.

use std::{collections::BTreeMap, fs::File, io::BufReader, path::Path};

use dorn_core::VersionReq;
use dorn_index::Backend;
use serde::Deserialize;

use crate::{
    archive::has_supported_archive_ext,
    model::{
        Ecosystem, QuarantineEntry, RawCandidate, RawDependency, github_slug, is_hex,
        normalize_homepage, parse_semver, validate_https_url,
    },
    pkgsrc::described_language,
    spdx_norm::normalize_license,
};

#[derive(Deserialize)]
struct Formula {
    name: String,
    desc: Option<String>,
    homepage: Option<String>,
    license: Option<String>,
    ruby_source_path: Option<String>,
    versions: Versions,
    urls: Urls,
    #[serde(default)]
    dependencies: Vec<String>,
    #[serde(default)]
    build_dependencies: Vec<String>,
    #[serde(default)]
    disabled: bool,
}

#[derive(Deserialize)]
struct Versions {
    stable: Option<String>,
}

#[derive(Deserialize)]
struct Urls {
    stable: Option<Source>,
}

#[derive(Deserialize)]
struct Source {
    url: Option<String>,
    checksum: Option<String>,
}

pub fn scan_homebrew(
    root: &Path,
    upstream_url: &str,
    upstream_revision: &str,
    candidates: &mut Vec<RawCandidate>,
    quarantine: &mut Vec<QuarantineEntry>,
) -> Result<(), String> {
    let path = root.join("formula.json");
    let file = File::open(&path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let formulae: Vec<Formula> = serde_json::from_reader(BufReader::new(file))
        .map_err(|e| format!("parse {}: {e}", path.display()))?;
    for formula in formulae {
        let upstream_ref = formula
            .ruby_source_path
            .clone()
            .unwrap_or_else(|| format!("formula.json#{}", formula.name));
        match convert(&formula, upstream_url, upstream_revision, &upstream_ref) {
            Ok(candidate) => candidates.push(candidate),
            Err((category, reason)) => quarantine.push(QuarantineEntry {
                ecosystem: Ecosystem::Homebrew,
                upstream_name: formula.name,
                version: formula.versions.stable,
                upstream_ref,
                category: category.into(),
                reason: reason.into(),
            }),
        }
    }
    Ok(())
}

fn convert(
    formula: &Formula,
    upstream_url: &str,
    upstream_revision: &str,
    upstream_ref: &str,
) -> Result<RawCandidate, (&'static str, &'static str)> {
    if formula.disabled {
        return Err(("disabled", "Homebrew formula is disabled"));
    }
    let version = formula
        .versions
        .stable
        .as_deref()
        .and_then(parse_semver)
        .ok_or(("non_semver", "no supported stable Homebrew version"))?;
    let source = formula
        .urls
        .stable
        .as_ref()
        .ok_or(("missing_source", "Homebrew formula has no stable source"))?;
    let source_url = source
        .url
        .as_deref()
        .and_then(validate_https_url)
        .filter(|url| has_supported_archive_ext(url))
        .ok_or((
            "unsupported_archive",
            "stable source is not a supported HTTPS archive",
        ))?;
    let sha256 = source
        .checksum
        .as_deref()
        .filter(|hash| is_hex(hash, 64))
        .ok_or(("missing_source", "stable archive has no SHA-256 checksum"))?;
    // shortcut: formulae without an explicit C/C++ description need a language export.
    let language = formula
        .desc
        .as_deref()
        .and_then(described_language)
        .ok_or((
            "unsupported_language",
            "formula description does not identify C/C++",
        ))?;
    let has_tool = |tool| formula.build_dependencies.iter().any(|dep| dep == tool);
    if ["go", "rust", "cargo", "ghc", "openjdk"]
        .into_iter()
        .any(has_tool)
    {
        return Err((
            "unsupported_language",
            "formula uses a non-C/C++ build tool",
        ));
    }
    let backend = match (
        has_tool("cmake"),
        has_tool("meson"),
        has_tool("autoconf") || has_tool("automake"),
    ) {
        (true, false, false) => Backend::Cmake,
        (false, true, false) => Backend::Meson,
        (false, false, true) => Backend::Autotools,
        _ => {
            return Err((
                "unknown_backend",
                "formula build dependencies do not identify one native backend",
            ));
        }
    };
    let license = formula
        .license
        .as_deref()
        .and_then(normalize_license)
        .ok_or((
            "invalid_license",
            "stable formula has no normalized SPDX license",
        ))?;

    Ok(RawCandidate {
        ecosystem: Ecosystem::Homebrew,
        upstream_name: formula.name.clone(),
        upstream_url: upstream_url.into(),
        upstream_ref: upstream_ref.into(),
        upstream_revision: upstream_revision.into(),
        version,
        license,
        homepage: formula.homepage.as_deref().and_then(normalize_homepage),
        repo_url: github_slug(&source_url).map(|slug| format!("https://github.com/{slug}")),
        repology_project: None,
        language: Some(language.into()),
        source_url,
        source_fallback: None,
        sha256: Some(sha256.to_ascii_lowercase()),
        sha512: None,
        sha1: None,
        allow_unpinned: false,
        backend,
        detect_backend: false,
        options: BTreeMap::new(),
        patches: Vec::new(),
        dependencies: formula
            .dependencies
            .iter()
            .map(|dep| RawDependency {
                upstream_name: dep.clone(),
                req: VersionReq::STAR,
                cfg: None,
                features: Vec::new(),
                optional: false,
                default_features: true,
            })
            .collect(),
        features: BTreeMap::new(),
        faithfulness: 50,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_source_not_bottle() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("formula.json"),
            include_str!("../tests/fixtures/a2-homebrew.json"),
        )
        .unwrap();
        let (mut candidates, mut quarantine) = (Vec::new(), Vec::new());
        scan_homebrew(
            root.path(),
            "https://formulae.brew.sh",
            "rev",
            &mut candidates,
            &mut quarantine,
        )
        .unwrap();
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].backend, Backend::Cmake);
        assert_eq!(candidates[0].dependencies[0].upstream_name, "dep");
        assert_eq!(quarantine[0].category, "missing_source");
    }
}
