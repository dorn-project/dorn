//! Defines materialization into a user prefix. Does not build artifacts or select versions.
//!
//! Windows symlinks may require privileges, and DLLs may need placement next to executables.
//! macOS packaging must account for install names and rpaths; Linux must account for RUNPATH.
//! Hardlinks share an inode with the CAS: never chmod or patch them through the prefix.
//! Relocation tools (e.g. patchelf and install_name_tool) may only touch reflinks or copies.
//! Use receipt digests to detect drift; uninstall must leave changed files untouched.

use std::path::{Path, PathBuf};

use dorn_cache::{ArtifactFile, ArtifactManifest};
use dorn_core::{Digest, PackageId};
use serde::{Deserialize, Serialize};

mod materialize;
pub use materialize::{install, uninstall, validate_prefix, verify};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid install path: {0:?}")]
    Path(PathBuf),
    #[error("install conflicts at {0:?}")]
    Conflict(Vec<PathBuf>),
    #[error("installed files are missing or modified: {0:?}")]
    Drift(Vec<PathBuf>),
    #[error("invalid receipt: {0:?}")]
    Receipt(PathBuf),
    #[error("invalid relocation metadata for {0:?}")]
    Relocation(PathBuf),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Cas(#[from] dorn_cas::Error),
    #[error(transparent)]
    Cache(#[from] Box<dorn_cache::Error>),
    #[error(transparent)]
    Decode(#[from] toml::de::Error),
    #[error(transparent)]
    Encode(#[from] toml::ser::Error),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkStrategy {
    Reflink,
    Hardlink,
    Copy,
    Symlink,
}

pub const DEFAULT_STRATEGIES: [LinkStrategy; 2] = [LinkStrategy::Reflink, LinkStrategy::Copy];

pub struct InstallRequest {
    pub prefix: PathBuf,
    pub cache_root: PathBuf,
    pub packages: Vec<(PackageId, ArtifactManifest)>,
    pub strategies: Vec<LinkStrategy>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallReceipt {
    pub package: PackageId,
    pub files: Vec<InstalledFile>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstalledFile {
    pub path: String,
    /// Digest of installed bytes after any relocation, or of a symlink's target text.
    pub digest: Digest,
    pub strategy: LinkStrategy,
}

/// Select an eligible strategy before filesystem probing. Hardlinks are opt-in and must
/// remain read-only; fall back to a private copy if a preference is ineligible.
pub fn choose_strategy(file: &ArtifactFile, preferred: &[LinkStrategy]) -> LinkStrategy {
    let preferred = if preferred.is_empty() {
        &DEFAULT_STRATEGIES
    } else {
        preferred
    };
    preferred
        .iter()
        .copied()
        .find(|strategy| match strategy {
            LinkStrategy::Hardlink => !file.needs_relocation,
            LinkStrategy::Symlink => false,
            _ => true,
        })
        .unwrap_or(LinkStrategy::Copy)
}

fn file_path(path: &str) -> Result<&Path, Error> {
    dorn_cache::validate_path(path).map_err(Box::new)?;
    if path
        .split('/')
        .next()
        .unwrap_or_default()
        .eq_ignore_ascii_case(".dorn")
    {
        return Err(Error::Path(path.into()));
    }
    Ok(Path::new(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_immutable_files_are_eligible_for_opt_in_hardlinks() {
        use LinkStrategy::{Copy, Hardlink, Reflink};

        let mut file = ArtifactFile {
            path: "lib/libdemo.so".into(),
            digest: Digest::of(b"demo"),
            executable: false,
            needs_relocation: false,
        };
        assert_eq!(DEFAULT_STRATEGIES, [Reflink, Copy]);
        assert_eq!(choose_strategy(&file, &[]), Reflink);
        assert_eq!(choose_strategy(&file, &[Hardlink, Reflink]), Hardlink);
        assert_eq!(choose_strategy(&file, &[Copy, Hardlink]), Copy);
        file.needs_relocation = true;
        assert_eq!(choose_strategy(&file, &[Hardlink, Reflink, Copy]), Reflink);
        assert_eq!(choose_strategy(&file, &[Hardlink]), Copy);
        assert_eq!(choose_strategy(&file, &[]), Reflink);
    }
}
