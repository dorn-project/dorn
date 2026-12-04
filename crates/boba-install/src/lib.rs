//! Defines materialization into a user prefix. Does not build artifacts or select versions.
//!
//! Windows symlinks may require privileges, and DLLs may need placement next to executables.
//! macOS packaging must account for install names and rpaths; Linux must account for RUNPATH.

use std::path::PathBuf;

use boba_cache::ArtifactManifest;
use boba_cas::LocalCas;
use boba_core::PackageId;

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

pub struct InstallRequest {
    pub prefix: PathBuf,
    pub artifacts: Vec<ArtifactManifest>,
    pub strategy_preference: Vec<LinkStrategy>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InstallReceipt {
    pub package: PackageId,
    pub files: Vec<String>,
}

pub fn install(_cas: &LocalCas, _req: &InstallRequest) -> Result<Vec<InstallReceipt>, Error> {
    Err(Error::Unimplemented("install artifacts"))
}
