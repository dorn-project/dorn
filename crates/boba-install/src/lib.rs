//! Defines materialization into a user prefix. Does not build artifacts or select versions.
//!
//! Windows symlinks may require privileges, and DLLs may need placement next to executables.
//! macOS packaging must account for install names and rpaths; Linux must account for RUNPATH.
//! Hardlinks share an inode with the CAS: never chmod or patch them through the prefix.
//! Relocation tools (e.g. patchelf and install_name_tool) may only touch reflinks or copies.
//! Use receipt digests to detect drift; uninstall must leave changed files untouched.

use std::path::PathBuf;

use boba_cache::{ArtifactFile, ArtifactManifest};
use boba_cas::LocalCas;
use boba_core::{Digest, PackageId};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("unimplemented: {0}")]
    Unimplemented(&'static str),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LinkStrategy {
    Reflink,
    Hardlink,
    Copy,
}

pub const DEFAULT_STRATEGIES: [LinkStrategy; 2] = [LinkStrategy::Reflink, LinkStrategy::Copy];

pub struct InstallRequest {
    pub prefix: PathBuf,
    pub packages: Vec<(PackageId, ArtifactManifest)>,
    pub strategies: Vec<LinkStrategy>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InstallReceipt {
    pub package: PackageId,
    pub files: Vec<InstalledFile>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InstalledFile {
    pub path: String,
    /// Digest of installed bytes, measured after any relocation.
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
        .find(|strategy| *strategy != LinkStrategy::Hardlink || !file.needs_relocation)
        .unwrap_or(LinkStrategy::Copy)
}

pub fn install(_cas: &LocalCas, _req: &InstallRequest) -> Result<Vec<InstallReceipt>, Error> {
    Err(Error::Unimplemented("install artifacts"))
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
