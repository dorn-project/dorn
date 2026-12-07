//! Automated multi-ecosystem importer, validator, deduplicator, and registry publisher
//! for Dorn Git registry format v1.
//!
//! # Source adapters
//!
//! In `src/<source>.rs`, expose a `pub fn scan_<source>(root: &Path,
//! upstream_url: &str, upstream_revision: &str, candidates: &mut Vec<RawCandidate>,
//! quarantine: &mut Vec<QuarantineEntry>) -> Result<(), String>`.
//! A `[[sources]]` entry supplies the ecosystem, the local checkout or materialized
//! snapshot path, the feed URL and an immutable revision. The caller prepares the
//! pinned input; scanners read it statically without executing upstream recipes.
//!
//! Append one candidate per supported C/C++ release, with the original ecosystem
//! name, normalized version and license, feed provenance, supported build backend
//! and dependencies using their ecosystem names. Supply the original archive URL
//! and hex SHA-256/SHA-512 for those exact bytes (including repacked archives),
//! or a legacy hex SHA-1 (download check only). Scanners need not download it.
//! The importer verifies the expected hash before emitting SHA-256 and BLAKE3.
//! If no upstream hash exists, set `allow_unpinned` only for a version-specific
//! HTTPS upstream archive. Its computed pin is recorded and ranks below an
//! upstream pin. Once published, the pin is immutable.
//! If upstream does not specify a license, leave it empty. The pipeline can look
//! it up at the GitHub archive ref, and checks SPDX expressions against the
//! configured `allowed_licenses` before selecting releases.
//!
//! Staging supports .tar.gz/.tgz, .tar.xz, .tar.bz2, .tar.zst and ZIP. Skip .tar.lz.
//! For a pinned source listed as HTTP, adapters may retain the original URL. The
//! pipeline tries the HTTPS form or a known HTTPS mirror and verifies the original
//! pin; it never fetches or publishes HTTP.
//!
//! For cppget only consider original upstream sources with a supported backend,
//! never build2 repacks. Include the homepage and project repository when known.
//! Leave the Repology identity unset if unknown; Repology supplies identity and
//! version signals, not recipes or hashes.
//! Set `detect_backend` with `Backend::Recipe` as a placeholder when the backend
//! must be inferred from the verified archive. When language is also unknown,
//! the importer requires independent C/C++ identity corroboration.
//!
//! Append a quarantine entry for each unsupported or invalid C/C++ recipe or
//! release, then continue. Skip unrelated packages; return `Err` for source-wide
//! failures (e.g. a missing input root). New adapters import metadata only, not
//! patches or build scripts.
//!
//! Registry maintainers can set string-valued `[build.options]` in
//! `packages/<name>/import.toml` to override options on newly imported releases.

pub mod alpine;
pub mod arch;
pub mod archive;
pub mod buildroot;
pub mod cget;
pub mod conan;
pub mod conda_forge;
pub mod cppget;
pub mod debian;
pub mod dedup;
pub mod freebsd;
pub mod gentoo;
pub mod github_license;
pub mod guix;
pub mod homebrew;
pub mod hunter;
pub mod macports;
pub mod model;
pub mod msys2;
pub mod nixpkgs;
pub mod openwrt;
pub mod patch;
pub mod pkgsrc;
pub mod repology;
pub mod spack;
pub mod spdx_norm;
pub mod vcpkg;
pub mod wrapdb;
pub mod xmake;
pub mod yocto;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

use dorn_core::{Digest, PackageName, Version};
use dorn_index::{
    Backend, Build, ConversionStatus, Dependency, FORMAT_VERSION, Metadata, PACKAGE_INDEX_DIR,
    PackageIndex, Provenance, Release, SourcePin, package_index_path, release_dir, verify_blob,
};
use serde::{Deserialize, Serialize};

use crate::{
    archive::{ArchiveCache, ExpectedHashes, VerifiedArchive, fetch_and_verify},
    dedup::{Canonicalizer, PackageProvenance, SelectedCandidate, deduplicate},
    model::{Ecosystem, QuarantineEntry, RawCandidate},
};

pub const IMPORTER_VERSION: &str = "0.1.0";

fn read_import_options(path: &Path) -> Result<BTreeMap<String, String>, String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct ImportOptions {
        build: BuildOptions,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct BuildOptions {
        options: BTreeMap<String, String>,
    }

    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(err) => return Err(format!("read {}: {err}", path.display())),
    };
    let config: ImportOptions =
        toml::from_str(&text).map_err(|err| format!("parse {}: {err}", path.display()))?;
    let options = config.build.options;
    if options.iter().any(|(key, value)| {
        key.is_empty() || key.chars().any(char::is_control) || value.contains('\0')
    }) {
        return Err(format!(
            "{}: invalid build option key or value",
            path.display()
        ));
    }
    Ok(options)
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ImportConfig {
    #[serde(default)]
    pub sources: Vec<SourceConfig>,
    #[serde(default)]
    pub canonical_names: BTreeMap<String, String>,
    #[serde(default)]
    pub wrapdb_licenses: BTreeMap<String, String>,
    #[serde(default)]
    pub hunter_licenses: BTreeMap<String, String>,
    #[serde(default)]
    pub cget_licenses: BTreeMap<String, String>,
    #[serde(default)]
    pub allowed_licenses: BTreeSet<String>,
    #[serde(default)]
    pub deny_packages: Vec<String>,
    /// Optional cap on how many newest versions per package to publish in a run.
    #[serde(default)]
    pub max_versions_per_package: Option<usize>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SourceConfig {
    pub ecosystem: Ecosystem,
    pub path: PathBuf,
    pub upstream_url: String,
    pub upstream_revision: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ImportStats {
    pub raw_candidates_by_ecosystem: BTreeMap<String, usize>,
    pub quarantined_by_ecosystem: BTreeMap<String, usize>,
    pub quarantined_by_category: BTreeMap<String, usize>,
    pub published_packages: usize,
    pub published_releases: usize,
    pub preserved_existing_releases: usize,
    pub deduplicated_overlaps: usize,
    pub archive_cache_hits: usize,
    pub archive_fetches: usize,
    pub archive_failures: usize,
    pub accepted_packages: usize,
    pub accepted_releases: usize,
    pub github_license_requests: u32,
    pub repology_eligible_identities: usize,
    pub repology_requests: u32,
    pub repology_matched: usize,
    pub repology_newer_projects: usize,
}

pub struct RunOptions {
    pub verify_archives: bool,
    pub jobs: usize,
    pub limit_packages: Option<usize>,
    pub only_packages: BTreeSet<String>,
    pub cache_path: Option<PathBuf>,
    pub repology: Option<repology::Options>,
    pub github_license: Option<github_license::Options>,
    pub baseline: Option<ImportConfig>,
    pub repology_baseline: Option<ImportConfig>,
    /// Emit `packages/<name>/index.json` authoring inputs only (do not write `git-index/v1/packages/`),
    /// letting `dorn-index build` / `scripts/publish.sh` generate and sign `git-index/v1/**`.
    pub authoring_only: bool,
}

impl Default for RunOptions {
    fn default() -> Self {
        Self {
            verify_archives: true,
            jobs: 8,
            limit_packages: None,
            only_packages: BTreeSet::new(),
            cache_path: None,
            repology: None,
            github_license: None,
            baseline: None,
            repology_baseline: None,
            authoring_only: false,
        }
    }
}

fn scan_source(
    src: &SourceConfig,
    config: &ImportConfig,
    out: &mut Vec<RawCandidate>,
    skips: &mut Vec<QuarantineEntry>,
) -> Result<(), String> {
    let (path, url, rev) = (
        &src.path,
        src.upstream_url.as_str(),
        src.upstream_revision.as_str(),
    );
    match src.ecosystem {
        Ecosystem::Conan => conan::scan_conan_center(path, url, rev, out, skips),
        Ecosystem::Vcpkg => vcpkg::scan_vcpkg(path, url, rev, out, skips),
        Ecosystem::Xmake => xmake::scan_xmake(path, url, rev, out, skips),
        Ecosystem::Spack => spack::scan_spack(path, url, rev, out, skips),
        Ecosystem::Wrapdb => {
            wrapdb::scan_wrapdb(path, url, rev, &config.wrapdb_licenses, out, skips)
        }
        Ecosystem::Hunter => {
            hunter::scan_hunter(path, url, rev, &config.hunter_licenses, out, skips)
        }
        Ecosystem::Build2 => cppget::scan_cppget(path, url, rev, out, skips),
        Ecosystem::Cget => cget::scan_cget(path, url, rev, &config.cget_licenses, out, skips),
        Ecosystem::Buildroot => buildroot::scan_buildroot(path, url, rev, out, skips),
        Ecosystem::Yocto => yocto::scan_yocto(path, url, rev, out, skips),
        Ecosystem::Openwrt => openwrt::scan_openwrt(path, url, rev, out, skips),
        Ecosystem::Nixpkgs => nixpkgs::scan_nixpkgs(path, url, rev, out, skips),
        Ecosystem::Guix => guix::scan_guix(path, url, rev, out, skips),
        Ecosystem::Gentoo => gentoo::scan_gentoo(path, url, rev, out, skips),
        Ecosystem::Freebsd => freebsd::scan_freebsd(path, url, rev, out, skips),
        Ecosystem::Pkgsrc => pkgsrc::scan_pkgsrc(path, url, rev, out, skips),
        Ecosystem::Macports => macports::scan_macports(path, url, rev, out, skips),
        Ecosystem::Homebrew => homebrew::scan_homebrew(path, url, rev, out, skips),
        Ecosystem::Debian => debian::scan_debian(path, url, rev, out, skips),
        Ecosystem::Alpine => alpine::scan_alpine(path, url, rev, out, skips),
        Ecosystem::Arch => arch::scan_arch(path, url, rev, out, skips),
        Ecosystem::Msys2 => msys2::scan_msys2(path, url, rev, out, skips),
        Ecosystem::CondaForge => conda_forge::scan_conda_forge(path, url, rev, out, skips),
        ecosystem => Err(format!("no adapter for ecosystem {}", ecosystem.as_str())),
    }
}

fn expected_hashes(candidate: &RawCandidate) -> ExpectedHashes<'_> {
    ExpectedHashes {
        sha1: candidate.sha1.as_deref(),
        sha256: candidate.sha256.as_deref(),
        sha512: candidate.sha512.as_deref(),
        allow_unpinned: candidate.allow_unpinned,
    }
}

fn archive_key(candidate: &RawCandidate) -> String {
    let key = expected_hashes(candidate).key(&candidate.source_url, &candidate.version);
    match &candidate.source_fallback {
        Some(fallback) => format!("{key}|fallback:{fallback}"),
        None => key,
    }
}

fn candidate_skip(candidate: &RawCandidate, category: &str, reason: &str) -> QuarantineEntry {
    QuarantineEntry {
        ecosystem: candidate.ecosystem,
        upstream_name: candidate.upstream_name.clone(),
        version: Some(candidate.version.to_string()),
        upstream_ref: candidate.upstream_ref.clone(),
        category: category.into(),
        reason: reason.into(),
    }
}

fn corroborate_candidates(
    candidates: &mut Vec<RawCandidate>,
    unchanged: &[RawCandidate],
    quarantine: &mut Vec<QuarantineEntry>,
) {
    let identities = |c: &RawCandidate| {
        let slug = c
            .repo_url
            .as_deref()
            .and_then(model::github_slug)
            .or_else(|| model::github_slug(&c.source_url))
            .or_else(|| c.homepage.as_deref().and_then(model::github_slug));
        c.repology_project
            .iter()
            .map(|project| format!("repology:{project}"))
            .chain(slug.map(|slug| format!("github:{slug}")))
            .collect::<Vec<_>>()
    };
    let mut known = BTreeMap::<_, BTreeMap<_, BTreeSet<_>>>::new();
    for c in candidates
        .iter()
        .chain(unchanged)
        .filter(|c| !c.detect_backend)
    {
        for identity in identities(c) {
            known
                .entry(identity)
                .or_default()
                .entry(c.version.clone())
                .or_default()
                .extend(spdx_norm::normalize_license(&c.license));
        }
    }
    candidates.retain_mut(|c| {
        if !c.detect_backend {
            return true;
        }
        let matches: Vec<_> = identities(c)
            .iter()
            .filter_map(|id| known.get(id))
            .collect();
        if c.language.is_none() && matches.is_empty() {
            quarantine.push(candidate_skip(
                c,
                "unknown_language",
                "no corroborating C/C++ project identity",
            ));
            return false;
        }
        if c.license.is_empty() {
            let licenses: BTreeSet<_> = matches
                .iter()
                .filter_map(|versions| versions.get(&c.version))
                .flatten()
                .filter(|license| !license.is_empty())
                .collect();
            if licenses.len() != 1 {
                quarantine.push(candidate_skip(
                    c,
                    "missing_license",
                    "no unambiguous license for this upstream version",
                ));
                return false;
            }
            c.license = (*licenses.first().unwrap()).clone();
        }
        true
    });
}

fn release_identity(c: &RawCandidate) -> (Ecosystem, String, String, Version) {
    (
        c.ecosystem,
        c.upstream_url.clone(),
        c.upstream_name.clone(),
        c.version.clone(),
    )
}

const ROOT_BACKENDS: [(&str, dorn_index::Backend); 3] = [
    ("CMakeLists.txt", dorn_index::Backend::Cmake),
    ("meson.build", dorn_index::Backend::Meson),
    ("configure", dorn_index::Backend::Autotools),
];

fn root_backend(verified: &VerifiedArchive) -> Option<dorn_index::Backend> {
    ROOT_BACKENDS
        .into_iter()
        .find_map(|(marker, backend)| verified.root_files.contains(marker).then_some(backend))
}

fn required_root_marker(
    backend: dorn_index::Backend,
    archive: &VerifiedArchive,
) -> Option<&'static str> {
    if !archive.root_files_checked && archive.root_files.is_empty() {
        return None;
    }
    ROOT_BACKENDS.into_iter().find_map(|(marker, expected)| {
        (expected == backend && !archive.root_files.contains(marker)).then_some(marker)
    })
}

/// Run the full multi-ecosystem import, deduplication, archive verification,
/// `dorn-index` validation, and idempotent emission into `output_dir`.
pub fn run_import(
    config: &ImportConfig,
    output_dir: &Path,
    opts: &RunOptions,
) -> Result<ImportStats, String> {
    let policy = config
        .allowed_licenses
        .iter()
        .map(|name| {
            spdx::license_id(name)
                .filter(|id| id.name == name && id.is_osi_approved() && !id.is_deprecated())
                .map(|id| id.name)
                .ok_or_else(|| {
                    format!("allowed_licenses requires an OSI-approved SPDX ID, got {name:?}")
                })
        })
        .collect::<Result<BTreeSet<_>, _>>()?;
    let mut raw_candidates: Vec<RawCandidate> = Vec::new();
    let mut unchanged = Vec::new();
    let mut quarantine: Vec<QuarantineEntry> = Vec::new();
    let compare = opts.baseline.as_ref().or(opts.repology_baseline.as_ref());
    let mut changed_releases = BTreeSet::new();

    for src in &config.sources {
        if !src.enabled {
            continue;
        }
        let baseline = compare.and_then(|config| {
            config
                .sources
                .iter()
                .find(|old| {
                    old.enabled
                        && old.ecosystem == src.ecosystem
                        && old.upstream_url == src.upstream_url
                })
                .map(|source| (config, source))
        });
        let same_revision =
            baseline.is_some_and(|(_, old)| old.upstream_revision == src.upstream_revision);
        let overrides_changed = baseline.is_some_and(|(old, _)| match src.ecosystem {
            Ecosystem::Wrapdb => old.wrapdb_licenses != config.wrapdb_licenses,
            Ecosystem::Hunter => old.hunter_licenses != config.hunter_licenses,
            Ecosystem::Cget => old.cget_licenses != config.cget_licenses,
            _ => false,
        });
        if opts.baseline.is_some() && same_revision && (!overrides_changed || !src.path.exists()) {
            if src.path.exists() {
                scan_source(src, config, &mut unchanged, &mut Vec::new())?;
            }
            continue;
        }
        let before = raw_candidates.len();
        if let Some((old_config, old)) = baseline.filter(|(_, old)| {
            if same_revision {
                overrides_changed && src.path.exists()
            } else {
                !old.path.as_os_str().is_empty()
            }
        }) {
            let mut previous = Vec::new();
            let mut current = Vec::new();
            scan_source(
                if same_revision { src } else { old },
                old_config,
                &mut previous,
                &mut Vec::new(),
            )?;
            scan_source(src, config, &mut current, &mut quarantine)?;
            let mut previous_by_key = BTreeMap::<_, Vec<_>>::new();
            for candidate in &mut previous {
                candidate
                    .upstream_revision
                    .clone_from(&src.upstream_revision);
                previous_by_key
                    .entry((&candidate.upstream_name, &candidate.version))
                    .or_default()
                    .push(&*candidate);
            }
            for candidate in current {
                let changed = !previous_by_key
                    .get(&(&candidate.upstream_name, &candidate.version))
                    .is_some_and(|matches| matches.contains(&&candidate));
                if changed {
                    changed_releases.insert(release_identity(&candidate));
                }
                if changed || opts.baseline.is_none() {
                    raw_candidates.push(candidate);
                } else {
                    unchanged.push(candidate);
                }
            }
        } else {
            scan_source(src, config, &mut raw_candidates, &mut quarantine)?;
            if compare.is_some() && (baseline.is_none() || opts.baseline.is_some()) {
                changed_releases.extend(raw_candidates[before..].iter().map(release_identity));
            }
        }
        let added = raw_candidates.len() - before;
        eprintln!(
            "[dorn-import] scanned {}: {} raw candidates",
            src.ecosystem.as_str(),
            added
        );
    }

    let mut stats = ImportStats::default();
    for c in &raw_candidates {
        *stats
            .raw_candidates_by_ecosystem
            .entry(c.ecosystem.as_str().to_owned())
            .or_insert(0) += 1;
    }

    let mut repology_cache = opts
        .repology
        .as_ref()
        .map(repology::Cache::load)
        .transpose()?;
    if let Some(cache) = &repology_cache {
        cache.apply(&mut raw_candidates);
        cache.apply(&mut unchanged);
    }

    let published = if raw_candidates.is_empty() {
        Vec::new()
    } else {
        published_indexes(output_dir)?
    };
    let canonicalize = |candidates: &[RawCandidate]| {
        Canonicalizer::build(
            &config.canonical_names,
            candidates.iter().chain(&unchanged),
            &published,
        )
    };
    if let Some(options) = &opts.github_license {
        if opts.only_packages.is_empty() {
            stats.github_license_requests = github_license::enrich(&mut raw_candidates, options)?;
        } else {
            let names = canonicalize(&raw_candidates)?;
            stats.github_license_requests = github_license::enrich(
                raw_candidates.iter_mut().filter(|c| {
                    opts.only_packages.contains(&c.upstream_name)
                        || names
                            .resolve(c.ecosystem, &c.upstream_name)
                            .is_some_and(|name| opts.only_packages.contains(&name.to_string()))
                }),
                options,
            )?;
        }
    }

    corroborate_candidates(&mut raw_candidates, &unchanged, &mut quarantine);
    raw_candidates.retain_mut(|c| {
        if c.license.trim().is_empty() {
            quarantine.push(candidate_skip(
                c,
                "missing_license",
                "no verified SPDX license for this release",
            ));
            return false;
        }
        let Some(license) = spdx_norm::normalize_license(&c.license) else {
            quarantine.push(candidate_skip(
                c,
                "invalid_license",
                &format!("unmappable license {:?}", c.license),
            ));
            return false;
        };
        let expression = spdx::Expression::parse(&license).expect("validated SPDX expression");
        if !expression
            .requirements()
            .any(|req| req.req.license.id().is_some())
        {
            quarantine.push(candidate_skip(
                c,
                "invalid_license",
                &format!("no recognized SPDX license in {license:?}"),
            ));
            return false;
        }
        if !spdx_norm::allowed(&expression, &policy) {
            quarantine.push(candidate_skip(
                c,
                "license_not_allowed",
                &format!("{license:?} does not satisfy allowed_licenses"),
            ));
            return false;
        }
        c.license = license;
        true
    });
    let deny: BTreeSet<String> = config.deny_packages.iter().cloned().collect();

    let mut cache = match &opts.cache_path {
        Some(p) => ArchiveCache::load(p)?,
        None => ArchiveCache::default(),
    };
    let mut canonicalizer = canonicalize(&raw_candidates)?;
    if let (Some(options), Some(repology_cache)) = (&opts.repology, &mut repology_cache) {
        let names: Vec<_> = raw_candidates
            .iter()
            .map(|c| {
                let name = canonicalizer.resolve(c.ecosystem, &c.upstream_name)?;
                let canonical = name.to_string();
                if deny.contains(&canonical)
                    || deny.contains(&c.upstream_name)
                    || deny.contains(&format!("{}:{}", c.ecosystem.as_str(), c.upstream_name))
                    || (!opts.only_packages.is_empty()
                        && !opts.only_packages.contains(&canonical)
                        && !opts.only_packages.contains(&c.upstream_name))
                {
                    return None;
                }
                let expected = expected_hashes(c);
                archive::source_metadata(&c.source_url, expected).ok()?;
                let archive = cache.entries.get(&archive_key(c));
                if c.detect_backend {
                    let archive = archive?;
                    if c.backend == Backend::Recipe {
                        root_backend(archive)?;
                    } else if !archive.root_files_checked
                        || required_root_marker(c.backend, archive).is_some()
                    {
                        return None;
                    }
                } else if archive.is_some_and(|a| required_root_marker(c.backend, a).is_some()) {
                    return None;
                }
                Some(name)
            })
            .collect();
        let mut overlaps = BTreeMap::<_, BTreeSet<_>>::new();
        for (c, name) in raw_candidates.iter().zip(&names) {
            if let Some(name) = name {
                overlaps.entry(name).or_default().insert(c.ecosystem);
            }
        }
        let ranks: Vec<_> = raw_candidates
            .iter()
            .zip(&names)
            .map(|(c, name)| {
                name.as_ref().map(|name| {
                    (
                        changed_releases.contains(&release_identity(c)),
                        overlaps[name].len(),
                    )
                })
            })
            .collect();
        let repology = repology::enrich(&mut raw_candidates, options, repology_cache, &ranks)?;
        stats.repology_eligible_identities = repology.eligible_identities;
        stats.repology_requests = repology.requests;
        stats.repology_matched = repology.matched;
        stats.repology_newer_projects = repology.newer_projects;
        canonicalizer = canonicalize(&raw_candidates)?;
    }
    let (mut selected, _skipped_policy) =
        deduplicate(raw_candidates, &canonicalizer, &opts.only_packages, &deny);

    // Group selected candidates by canonical package so we can apply per-package version cap
    // and optional package limit deterministically.
    let mut by_pkg: BTreeMap<PackageName, Vec<SelectedCandidate>> = BTreeMap::new();
    for sc in selected.drain(..) {
        by_pkg
            .entry(sc.canonical_name.clone())
            .or_default()
            .push(sc);
    }

    if let Some(max_vers) = config.max_versions_per_package {
        for list in by_pkg.values_mut() {
            // Keep the newest SemVer versions (descending SemVer precedence).
            list.sort_by(|a, b| b.winner.version.cmp(&a.winner.version));
            list.truncate(max_vers);
        }
    }

    let mut pkg_list: Vec<(PackageName, Vec<SelectedCandidate>)> = by_pkg.into_iter().collect();
    stats.accepted_packages = pkg_list.len();
    stats.accepted_releases = pkg_list.iter().map(|(_, releases)| releases.len()).sum();
    if let Some(limit) = opts.limit_packages {
        pkg_list.truncate(limit);
    }
    let pkg_list = pkg_list
        .into_iter()
        .map(|(name, candidates)| {
            let dir = output_dir.join("packages").join(name.to_string());
            let options = read_import_options(&dir.join("import.toml"))?;
            Ok((name, candidates, dir.join("index.json"), options))
        })
        .collect::<Result<Vec<_>, String>>()?;

    // Flatten tasks for parallel archive verification.
    let mut verify_targets = Vec::new();
    let mut seen_keys: BTreeSet<String> = BTreeSet::new();
    for (_, list, _, _) in &pkg_list {
        for sc in list {
            let key = archive_key(&sc.winner);
            let cache_fresh = cache
                .entries
                .get(&key)
                .is_some_and(|v| !opts.verify_archives || v.root_files_checked);
            if cache_fresh {
                stats.archive_cache_hits += 1;
            } else if opts.verify_archives && seen_keys.insert(key.clone()) {
                verify_targets.push((key, &sc.winner));
            }
        }
    }

    type FetchedEntry = (String, VerifiedArchive);
    let fetch_errors: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());
    let new_cache_entries: Mutex<Vec<FetchedEntry>> = Mutex::new(Vec::new());

    if opts.verify_archives && !verify_targets.is_empty() {
        let total = verify_targets.len();
        eprintln!(
            "[dorn-import] verifying {} uncached archives ({} threads)...",
            total,
            opts.jobs.max(1)
        );
        let jobs = opts.jobs.max(1);
        let chunk_size = total.div_ceil(jobs);
        let done_counter = &Mutex::new(0usize);
        let new_cache_ref = &new_cache_entries;
        let fetch_errors_ref = &fetch_errors;
        std::thread::scope(|s| {
            for chunk in verify_targets.chunks(chunk_size) {
                s.spawn(move || {
                    for (key, candidate) in chunk {
                        match fetch_and_verify(
                            &candidate.source_url,
                            candidate.source_fallback.as_deref(),
                            expected_hashes(candidate),
                        ) {
                            Ok(verified) => {
                                new_cache_ref.lock().unwrap().push((key.clone(), verified));
                            }
                            Err(err) => {
                                fetch_errors_ref.lock().unwrap().insert(key.clone(), err);
                            }
                        }
                        let mut c = done_counter.lock().unwrap();
                        *c += 1;
                        if *c % 50 == 0 || *c == total {
                            eprintln!("[dorn-import] verified {}/{} archives", *c, total);
                        }
                    }
                });
            }
        });
    }

    let fetched = new_cache_entries.into_inner().unwrap();
    stats.archive_fetches = fetched.len();
    cache.entries.extend(fetched);
    let errors_map = fetch_errors.into_inner().unwrap();
    stats.archive_failures = errors_map.len();

    if let Some(p) = &opts.cache_path {
        cache.save(p)?;
    }

    let importer_version: Version = IMPORTER_VERSION
        .parse()
        .map_err(|e| format!("invalid IMPORTER_VERSION: {e}"))?;

    // Assemble, validate, and write PackageIndex authoring inputs + shards + sidecars + provenance.
    for (pkg_name, candidates_for_pkg, authoring_path, import_options) in pkg_list {
        let shard_rel = package_index_path(&pkg_name);
        let shard_path = output_dir.join(&shard_rel);

        // Preserve already-published releases per SPEC.md immutability rule.
        let existing_path = if authoring_path.is_file() {
            Some(&authoring_path)
        } else if shard_path.is_file() {
            Some(&shard_path)
        } else {
            None
        };
        let mut versions_by_str: BTreeMap<String, Release> = BTreeMap::new();
        if let Some(path) = existing_path {
            let existing_bytes = fs::read(path)
                .map_err(|e| format!("read existing shard {}: {e}", path.display()))?;
            let existing = PackageIndex::parse(&existing_bytes)
                .map_err(|e| format!("parse existing shard {}: {e}", path.display()))?;
            for rel in existing.versions {
                stats.preserved_existing_releases += 1;
                versions_by_str.insert(rel.version.to_string(), rel);
            }
        }

        let mut pkg_prov = PackageProvenance {
            name: pkg_name.to_string(),
            versions: BTreeMap::new(),
        };

        let mut sidecars_to_write: Vec<(PathBuf, Vec<u8>)> = Vec::new();

        for mut sc in candidates_for_pkg {
            let ver_str = sc.winner.version.to_string();
            if versions_by_str.contains_key(&ver_str) {
                continue;
            }
            let key = archive_key(&sc.winner);
            let verified = match cache.entries.get(&key) {
                Some(v) => v.clone(),
                None => {
                    let reason = errors_map
                        .get(&key)
                        .cloned()
                        .unwrap_or_else(|| "archive not verified".into());
                    quarantine.push(QuarantineEntry {
                        ecosystem: sc.winner.ecosystem,
                        upstream_name: sc.winner.upstream_name.clone(),
                        version: Some(ver_str),
                        upstream_ref: sc.winner.upstream_ref.clone(),
                        category: "archive_verification_failed".into(),
                        reason,
                    });
                    continue;
                }
            };

            if sc.winner.detect_backend && sc.winner.backend == Backend::Recipe {
                let Some(backend) = root_backend(&verified) else {
                    quarantine.push(candidate_skip(
                        &sc.winner,
                        "missing_root_build_file",
                        "verified archive lacks a supported root build file",
                    ));
                    continue;
                };
                sc.provenance.selection_reason = sc
                    .provenance
                    .selection_reason
                    .replace("backend recipe", &format!("backend {}", backend.as_str()));
                sc.winner.backend = backend;
                sc.provenance.candidates[0].backend = backend.as_str().to_owned();
            }

            // Verify root build-system marker file whenever archive layout was inspected.
            if let Some(marker) = required_root_marker(sc.winner.backend, &verified) {
                quarantine.push(QuarantineEntry {
                    ecosystem: sc.winner.ecosystem,
                    upstream_name: sc.winner.upstream_name.clone(),
                    version: Some(ver_str),
                    upstream_ref: sc.winner.upstream_ref.clone(),
                    category: "missing_root_build_file".into(),
                    reason: format!(
                        "archive root after strip_components={} lacks required {marker}",
                        verified.strip_components
                    ),
                });
                continue;
            }

            // Map dependencies to canonical names and build sorted unique list.
            let mut dep_map: BTreeMap<(PackageName, Option<String>, Option<String>), Dependency> =
                BTreeMap::new();
            let mut dep_name_map: BTreeMap<String, PackageName> = BTreeMap::new();
            let mut dep_failed = None;
            for raw_dep in &sc.winner.dependencies {
                let Some(mapped) =
                    canonicalizer.resolve(sc.winner.ecosystem, &raw_dep.upstream_name)
                else {
                    dep_failed = Some(format!(
                        "unmappable dependency name {:?}",
                        raw_dep.upstream_name
                    ));
                    break;
                };
                dep_name_map.insert(raw_dep.upstream_name.clone(), mapped.clone());
                let dep_key = (
                    mapped.clone(),
                    None,
                    raw_dep.cfg.as_ref().map(ToString::to_string),
                );
                let mut feats = raw_dep.features.clone();
                feats.sort();
                feats.dedup();
                dep_map.entry(dep_key).or_insert(Dependency {
                    name: mapped,
                    source: None,
                    req: raw_dep.req.clone(),
                    cfg: raw_dep.cfg.clone(),
                    features: feats,
                    optional: raw_dep.optional,
                    default_features: raw_dep.default_features,
                });
            }
            if let Some(reason) = dep_failed {
                quarantine.push(QuarantineEntry {
                    ecosystem: sc.winner.ecosystem,
                    upstream_name: sc.winner.upstream_name.clone(),
                    version: Some(ver_str),
                    upstream_ref: sc.winner.upstream_ref.clone(),
                    category: "invalid_dependency".into(),
                    reason,
                });
                continue;
            }
            let dependencies: Vec<Dependency> = dep_map.into_values().collect();
            let optional_dep_names: BTreeSet<PackageName> = dependencies
                .iter()
                .filter(|d| d.optional)
                .map(|d| d.name.clone())
                .collect();

            // Rewrite feature implications `dep:<upstream>` -> `dep:<canonical>` and filter invalid refs.
            let mut features: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for (fname, enables) in &sc.winner.features {
                let mut mapped_enables = Vec::new();
                for item in enables {
                    if let Some(up) = item.strip_prefix("dep:") {
                        if let Some(canon) = dep_name_map.get(up) {
                            if optional_dep_names.contains(canon) {
                                mapped_enables.push(format!("dep:{canon}"));
                            }
                        }
                    } else if item == "default" || sc.winner.features.contains_key(item) {
                        mapped_enables.push(item.clone());
                    }
                }
                mapped_enables.sort();
                mapped_enables.dedup();
                features.insert(fname.clone(), mapped_enables);
            }

            // Prepare sidecar patch digests & files.
            let rel_dir = release_dir(&pkg_name, &sc.winner.version);
            let mut patch_digests = Vec::with_capacity(sc.winner.patches.len());
            for (idx, p) in sc.winner.patches.iter().enumerate() {
                let digest = Digest::of(&p.bytes);
                patch_digests.push(digest);
                let patch_rel = format!("{rel_dir}/patches/{:04}.patch", idx + 1);
                sidecars_to_write.push((output_dir.join(patch_rel), p.bytes.clone()));
            }

            let mut build_options = sc.winner.options.clone();
            if sc.winner.backend == dorn_index::Backend::Cmake {
                build_options
                    .entry("cmake.BUILD_SHARED_LIBS".to_owned())
                    .or_insert_with(|| "OFF".to_owned());
                build_options
                    .entry("cmake.BUILD_TESTING".to_owned())
                    .or_insert_with(|| "OFF".to_owned());
                build_options
                    .entry("cmake.CMAKE_POLICY_VERSION_MINIMUM".to_owned())
                    .or_insert_with(|| "3.5".to_owned());
            }
            build_options.extend(import_options.clone());

            let release = Release {
                version: sc.winner.version.clone(),
                yanked: false,
                metadata: Metadata {
                    license: sc.winner.license.clone(),
                    homepage: sc.winner.homepage.clone(),
                    language: sc.winner.language.clone(),
                },
                source: SourcePin {
                    url: verified
                        .download_url
                        .unwrap_or_else(|| sc.winner.source_url.clone()),
                    blake3: verified.blake3,
                    sha256: verified.sha256,
                    sha512: verified.sha512,
                    strip_components: verified.strip_components,
                },
                dependencies,
                features,
                build: Build {
                    source_subdir: None,
                    backend: sc.winner.backend,
                    options: build_options,
                    recipe: None,
                    patches: patch_digests,
                },
                provenance: Provenance {
                    ecosystem: sc.winner.ecosystem.as_str().to_owned(),
                    upstream_url: Some(sc.winner.upstream_url.clone()),
                    upstream_ref: Some(sc.winner.upstream_ref.clone()),
                    upstream_revision: Some(sc.winner.upstream_revision.clone()),
                    importer_version: Some(importer_version.clone()),
                    status: ConversionStatus::Verified,
                },
            };

            if let Err(err) = release.validate() {
                quarantine.push(QuarantineEntry {
                    ecosystem: sc.winner.ecosystem,
                    upstream_name: sc.winner.upstream_name.clone(),
                    version: Some(ver_str),
                    upstream_ref: sc.winner.upstream_ref.clone(),
                    category: "index_validation_failed".into(),
                    reason: format!("dorn-index Release::validate failed: {err}"),
                });
                continue;
            }

            if sc.was_deduplicated {
                stats.deduplicated_overlaps += 1;
            }
            pkg_prov.versions.insert(ver_str.clone(), sc.provenance);
            versions_by_str.insert(ver_str, release);
        }

        if versions_by_str.is_empty() {
            continue;
        }

        let shard = PackageIndex {
            schema: FORMAT_VERSION,
            name: pkg_name.clone(),
            versions: versions_by_str.into_values().collect(),
        };
        let canonical_bytes = shard
            .canonical_bytes()
            .map_err(|e| format!("canonical encode {pkg_name}: {e}"))?;
        // Round-trip verification against dorn-index parser.
        PackageIndex::parse(&canonical_bytes)
            .map_err(|e| format!("round-trip validate {pkg_name}: {e}"))?;

        for (p_path, p_bytes) in sidecars_to_write {
            if let Some(parent) = p_path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("create patch dir {}: {e}", parent.display()))?;
            }
            fs::write(&p_path, &p_bytes)
                .map_err(|e| format!("write patch {}: {e}", p_path.display()))?;
        }

        if !pkg_prov.versions.is_empty() {
            let prov_path = output_dir.join(format!("import/provenance/{pkg_name}.json"));
            match fs::read(&prov_path) {
                Ok(bytes) => {
                    let mut old: PackageProvenance = serde_json::from_slice(&bytes)
                        .map_err(|e| format!("parse provenance {}: {e}", prov_path.display()))?;
                    old.versions.append(&mut pkg_prov.versions);
                    pkg_prov.versions = old.versions;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("read provenance {}: {e}", prov_path.display())),
            }
            if let Some(parent) = prov_path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("create provenance dir {}: {e}", parent.display()))?;
            }
            let prov_json = serde_json::to_string_pretty(&pkg_prov)
                .map_err(|e| format!("encode provenance: {e}"))?;
            fs::write(&prov_path, format!("{prov_json}\n"))
                .map_err(|e| format!("write provenance {}: {e}", prov_path.display()))?;
        }

        if let Some(parent) = authoring_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("create authoring dir {}: {e}", parent.display()))?;
        }
        fs::write(&authoring_path, &canonical_bytes)
            .map_err(|e| format!("write authoring index {}: {e}", authoring_path.display()))?;

        if !opts.authoring_only {
            if let Some(parent) = shard_path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("create dir {}: {e}", parent.display()))?;
            }
            fs::write(&shard_path, &canonical_bytes)
                .map_err(|e| format!("write shard {}: {e}", shard_path.display()))?;
        }

        stats.published_packages += 1;
        stats.published_releases += shard.versions.len();
    }

    // Sort quarantine deterministically and compute stats.
    quarantine.sort();
    quarantine.dedup();
    for q in &quarantine {
        *stats
            .quarantined_by_ecosystem
            .entry(q.ecosystem.as_str().to_owned())
            .or_insert(0) += 1;
        *stats
            .quarantined_by_category
            .entry(q.category.clone())
            .or_insert(0) += 1;
    }

    // Write quarantine report and human-readable summary under import/reports/.
    let reports_dir = output_dir.join("import/reports");
    fs::create_dir_all(&reports_dir).map_err(|e| format!("create reports dir: {e}"))?;

    let quarantine_json = serde_json::to_string_pretty(&quarantine)
        .map_err(|e| format!("encode quarantine.json: {e}"))?;
    fs::write(
        reports_dir.join("quarantine.json"),
        format!("{quarantine_json}\n"),
    )
    .map_err(|e| format!("write quarantine.json: {e}"))?;

    let summary_md = render_summary(&stats, quarantine.len());
    fs::write(reports_dir.join("summary.md"), summary_md)
        .map_err(|e| format!("write summary.md: {e}"))?;

    Ok(stats)
}

fn render_summary(stats: &ImportStats, total_quarantined: usize) -> String {
    let mut out = String::new();
    out.push_str("# Package Ecosystem Import Summary\n\n");
    out.push_str(&format!(
        "- **Accepted before archive verification:** {} packages / {} releases\n- **GitHub license requests:** {}\n",
        stats.accepted_packages, stats.accepted_releases, stats.github_license_requests,
    ));
    out.push_str(&format!(
        "- **Published packages:** {}\n- **Published releases:** {} ({} preserved from existing registry)\n- **Cross-ecosystem deduplicated overlaps:** {}\n- **Quarantined entries:** {}\n- **Archive cache hits / live fetches / failures:** {} / {} / {}\n\n",
        stats.published_packages,
        stats.published_releases,
        stats.preserved_existing_releases,
        stats.deduplicated_overlaps,
        total_quarantined,
        stats.archive_cache_hits,
        stats.archive_fetches,
        stats.archive_failures,
    ));
    if stats.repology_eligible_identities != 0
        || stats.repology_requests != 0
        || stats.repology_matched != 0
    {
        out.push_str(&format!(
            "- **Repology eligible identities:** {}\n",
            stats.repology_eligible_identities
        ));
        out.push_str(&format!(
            "- **Repology requests / matched candidates / projects with newer versions:** {} / {} / {}\n\n",
            stats.repology_requests, stats.repology_matched, stats.repology_newer_projects,
        ));
    }

    out.push_str("## Raw Candidates by Ecosystem\n\n| Ecosystem | Raw Candidates | Quarantined |\n| --- | ---: | ---: |\n");
    let mut ecos: BTreeSet<&String> = stats.raw_candidates_by_ecosystem.keys().collect();
    ecos.extend(stats.quarantined_by_ecosystem.keys());
    for eco in ecos {
        let raw = stats
            .raw_candidates_by_ecosystem
            .get(eco)
            .copied()
            .unwrap_or(0);
        let q = stats
            .quarantined_by_ecosystem
            .get(eco)
            .copied()
            .unwrap_or(0);
        out.push_str(&format!("| {eco} | {raw} | {q} |\n"));
    }

    out.push_str("\n## Quarantine Breakdown by Category\n\n| Category | Count |\n| --- | ---: |\n");
    for (cat, count) in &stats.quarantined_by_category {
        out.push_str(&format!("| `{cat}` | {count} |\n"));
    }
    out
}

/// Validate every package shard and all referenced sidecar patches/recipes in
/// `registry_dir` using `dorn-index`.
pub fn validate_registry_dir(registry_dir: &Path) -> Result<(usize, usize), String> {
    let root = registry_dir.join(PACKAGE_INDEX_DIR);
    if !root.is_dir() {
        return Err(format!("missing {}", root.display()));
    }
    let mut files = Vec::new();
    collect_json_files(&root, &mut files)?;
    files.sort();

    let mut total_packages = 0usize;
    let mut total_releases = 0usize;
    for path in files {
        let rel = path
            .strip_prefix(&root)
            .map_err(|e| format!("strip prefix: {e}"))?;
        let expected_name = rel
            .to_string_lossy()
            .strip_suffix(".json")
            .ok_or_else(|| format!("non-json shard {}", path.display()))?
            .replace('\\', "/");

        let bytes = fs::read(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
        let index = PackageIndex::parse(&bytes)
            .map_err(|e| format!("invalid shard {}: {e}", path.display()))?;
        if index.name.to_string() != expected_name {
            return Err(format!(
                "shard {} declares name {:?}, expected {:?}",
                path.display(),
                index.name.to_string(),
                expected_name
            ));
        }
        for release in &index.versions {
            let rdir = registry_dir.join(release_dir(&index.name, &release.version));
            for (i, digest) in release.build.patches.iter().enumerate() {
                let ppath = rdir.join(format!("patches/{:04}.patch", i + 1));
                let pbytes = fs::read(&ppath)
                    .map_err(|e| format!("missing sidecar patch {}: {e}", ppath.display()))?;
                verify_blob(&pbytes, digest)
                    .map_err(|e| format!("patch digest mismatch {}: {e}", ppath.display()))?;
            }
            if release.build.backend == Backend::Recipe {
                let rpath = rdir.join("recipe.toml");
                let rbytes = fs::read(&rpath)
                    .map_err(|e| format!("missing sidecar recipe {}: {e}", rpath.display()))?;
                release
                    .verify_recipe(&index.name, &rbytes)
                    .map_err(|e| format!("invalid recipe {}: {e}", rpath.display()))?;
            }
            total_releases += 1;
        }
        total_packages += 1;
    }
    Ok((total_packages, total_releases))
}

fn published_indexes(dir: &Path) -> Result<Vec<PackageIndex>, String> {
    let mut indexes = BTreeMap::new();
    for (root, authoring) in [
        (dir.join(PACKAGE_INDEX_DIR), false),
        (dir.join("packages"), true),
    ] {
        if !root.is_dir() {
            continue;
        }
        let mut files = Vec::new();
        collect_json_files(&root, &mut files)?;
        for path in files {
            if authoring && path.file_name().is_none_or(|name| name != "index.json") {
                continue;
            }
            let bytes = fs::read(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
            let index = PackageIndex::parse(&bytes)
                .map_err(|e| format!("invalid package index {}: {e}", path.display()))?;
            indexes.insert(index.name.clone(), index);
        }
    }
    Ok(indexes.into_values().collect())
}

fn collect_json_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    for entry in fs::read_dir(dir).map_err(|e| format!("read {}: {e}", dir.display()))? {
        let entry = entry.map_err(|e| format!("dir entry: {e}"))?;
        let path = entry.path();
        if path.is_dir() {
            collect_json_files(&path, out)?;
        } else if path.extension().is_some_and(|e| e == "json") {
            out.push(path);
        }
    }
    Ok(())
}
