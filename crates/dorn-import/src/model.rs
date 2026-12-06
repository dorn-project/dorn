//! Intermediate data model for ecosystem candidates, quarantine entries, and shared helpers.

use std::collections::BTreeMap;

use dorn_core::{Version, VersionReq, cfg::CfgExpr};
use dorn_index::Backend;
use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Ecosystem {
    Vcpkg,
    Conan,
    Wrapdb,
    Xmake,
    Spack,
    Hunter,
    Build2,
    Clib,
    Buckaroo,
    Cget,
    Nixpkgs,
    Debian,
    Freebsd,
    Guix,
    Gentoo,
    #[serde(rename = "conda-forge")]
    CondaForge,
    Macports,
    Homebrew,
    Msys2,
    Buildroot,
    Yocto,
    Pkgsrc,
    Openwrt,
    Alpine,
    Arch,
}

impl Ecosystem {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Vcpkg => "vcpkg",
            Self::Conan => "conan",
            Self::Wrapdb => "wrapdb",
            Self::Xmake => "xmake",
            Self::Spack => "spack",
            Self::Hunter => "hunter",
            Self::Build2 => "build2",
            Self::Clib => "clib",
            Self::Buckaroo => "buckaroo",
            Self::Cget => "cget",
            Self::Nixpkgs => "nixpkgs",
            Self::Debian => "debian",
            Self::Freebsd => "freebsd",
            Self::Guix => "guix",
            Self::Gentoo => "gentoo",
            Self::CondaForge => "conda-forge",
            Self::Macports => "macports",
            Self::Homebrew => "homebrew",
            Self::Msys2 => "msys2",
            Self::Buildroot => "buildroot",
            Self::Yocto => "yocto",
            Self::Pkgsrc => "pkgsrc",
            Self::Openwrt => "openwrt",
            Self::Alpine => "alpine",
            Self::Arch => "arch",
        }
    }
}

/// A parsed, completeness-checked candidate release from one upstream ecosystem,
/// prior to cross-ecosystem deduplication and archive BLAKE3 verification.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RawCandidate {
    pub ecosystem: Ecosystem,
    pub upstream_name: String,
    /// URL of the ecosystem feed, not the software project's repository.
    pub upstream_url: String,
    /// Entry path relative to the feed root, or a stable record identifier.
    pub upstream_ref: String,
    pub upstream_revision: String,
    pub version: Version,
    pub license: String,
    pub homepage: Option<String>,
    /// Source-code repository of the software project, when known from metadata.
    pub repo_url: Option<String>,
    /// Exact, verified Repology project name, if known; never guess from a package name.
    pub repology_project: Option<String>,
    pub language: Option<String>,
    pub source_url: String,
    pub source_fallback: Option<String>,
    pub sha256: Option<String>,
    pub sha512: Option<String>,
    /// Legacy upstream download check only; never a published registry pin.
    pub sha1: Option<String>,
    /// Opt in only for a version-specific upstream source with no available upstream pin.
    pub allow_unpinned: bool,
    pub backend: Backend,
    /// Infer the backend from verified archive root markers; if language is absent, require C/C++ corroboration.
    pub detect_backend: bool,
    pub options: BTreeMap<String, String>,
    pub patches: Vec<RawPatch>,
    pub dependencies: Vec<RawDependency>,
    pub features: BTreeMap<String, Vec<String>>,
    /// Completeness/faithfulness score hint from the ecosystem parser (0..100).
    pub faithfulness: u32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RawPatch {
    pub name: String,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RawDependency {
    pub upstream_name: String,
    pub req: VersionReq,
    pub cfg: Option<CfgExpr>,
    pub features: Vec<String>,
    pub optional: bool,
    pub default_features: bool,
}

/// A recipe or release that failed static conversion, completeness, archive verification,
/// or `dorn-index` validation. Never published into `git-index/v1/packages/`.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
pub struct QuarantineEntry {
    pub ecosystem: Ecosystem,
    pub upstream_name: String,
    pub version: Option<String>,
    pub upstream_ref: String,
    pub category: String,
    pub reason: String,
}

/// Parse a numeric or SemVer version string into a `semver::Version`.
/// Accepts `1.2.3`, `1.2` -> `1.2.0`, `1` -> `1.0.0`, `v1.2.3` -> `1.2.3`,
/// and `1.2.3.4` -> rejected (lossy).
pub fn parse_semver(raw: &str) -> Option<Version> {
    let trimmed = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(v) = trimmed.parse::<Version>() {
        return Some(v);
    }
    if !trimmed.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return None;
    }
    let parts: Vec<&str> = trimmed.split('.').collect();
    if parts.is_empty() || parts.len() > 3 || parts.iter().any(|p| p.is_empty()) {
        return None;
    }
    let major: u64 = parts[0].parse().ok()?;
    let minor: u64 = parts.get(1).map_or(Ok(0), |p| p.parse()).ok()?;
    let patch: u64 = parts.get(2).map_or(Ok(0), |p| p.parse()).ok()?;
    Some(Version::new(major, minor, patch))
}

/// Validate and normalize an HTTP(S) homepage URL.
pub fn normalize_homepage(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|c| c == '\\' || c.is_control() || c.is_whitespace())
    {
        return None;
    }
    let url = Url::parse(trimmed).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    Some(trimmed.to_owned())
}

/// Validate a strict HTTPS source archive URL (no userinfo, no fragment, no whitespace).
pub fn validate_https_url(raw: &str) -> Option<String> {
    validate_source_url(raw).filter(|url| url.starts_with("https://"))
}

/// Validate source metadata. HTTP URLs may only be used after a pinned HTTPS download.
pub fn validate_source_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://"))
        || trimmed
            .chars()
            .any(|c| c == '\\' || c.is_control() || c.is_whitespace())
    {
        return None;
    }
    let url = Url::parse(trimmed).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    Some(trimmed.to_owned())
}

/// Validate lowercase hex string of exact length.
pub fn is_hex(value: &str, len: usize) -> bool {
    value.len() == len && value.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Extract a normalized GitHub `owner/repo` pair from a homepage or archive URL if present.
pub fn github_slug(url: &str) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    if host != "github.com" && host != "www.github.com" {
        return None;
    }
    let mut segs = parsed.path_segments()?;
    let owner = segs.next()?.trim().to_ascii_lowercase();
    let repo = segs
        .next()?
        .trim()
        .trim_end_matches(".git")
        .to_ascii_lowercase();
    if owner.is_empty() || repo.is_empty() {
        return None;
    }
    Some(format!("{owner}/{repo}"))
}

/// Sanitize a single name segment to match Dorn's `[a-z][a-z0-9_-]{0,63}` rule.
pub fn sanitize_segment(raw: &str) -> Option<String> {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-' || ch == '_' {
            out.push(ch);
        } else if ch == '.' || ch == '+' {
            out.push('-');
        } else {
            return None;
        }
    }
    let trimmed = out.trim_matches(|c| c == '-' || c == '_').to_owned();
    if trimmed.is_empty() || trimmed.len() > 64 || !trimmed.as_bytes()[0].is_ascii_lowercase() {
        return None;
    }
    // Reject DOS device names per SPEC.md
    if matches!(
        trimmed.as_str(),
        "con"
            | "prn"
            | "aux"
            | "nul"
            | "com1"
            | "com2"
            | "com3"
            | "com4"
            | "com5"
            | "com6"
            | "com7"
            | "com8"
            | "com9"
            | "lpt1"
            | "lpt2"
            | "lpt3"
            | "lpt4"
            | "lpt5"
            | "lpt6"
            | "lpt7"
            | "lpt8"
            | "lpt9"
    ) {
        return None;
    }
    Some(trimmed)
}
