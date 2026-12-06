//! Provides package metadata and imports source blobs into CAS. Does not resolve versions or unpack sources.

mod archive_response;
pub mod foreign;
mod git;
mod local;
mod sparse;

use std::collections::BTreeMap;

use dorn_cas::LocalCas;
use dorn_core::{Digest, PackageId, PackageName, PackageSummary};

pub use foreign::{ForeignIndex, ForeignPin, ForeignRegistry, ForeignRelease, ReadFile};
pub use git::{GitRegistry, GitRegistryConfig, GitSnapshot, Sidecars, verify_archive};
pub use local::LocalRegistry;
pub use sparse::SparseHttpRegistry;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("registry I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid registry index: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("invalid registry index: {0}")]
    Index(String),
    #[error("registry source for {0:?} was not found")]
    MissingSource(PackageId),
    #[error("upstream download metadata for {0:?} changed since it was locked; run `dorn lock`")]
    Relock(Box<PackageId>),
    #[error("source checksum mismatch: expected {expected}, got {actual}")]
    Checksum { expected: Digest, actual: Digest },
    #[error("expected an archive, got {received} from {url}")]
    UnexpectedArchiveResponse { url: String, received: String },
    #[error(transparent)]
    Cas(#[from] dorn_cas::Error),
    #[error("registry request for {url}: {message}")]
    Http { url: String, message: String },
    #[error("Git registry: {0}")]
    Git(String),
    #[error("registry metadata or source is unavailable offline: {0}")]
    Offline(String),
    #[error("unimplemented: {0}")]
    Unimplemented(&'static str),
}

pub trait Registry {
    fn name(&self) -> &str;
    /// Whether version lookups may be prefetched while considering unselected releases.
    fn can_prefetch_versions(&self) -> bool {
        true
    }
    fn versions(&self, name: &PackageName) -> Result<Vec<PackageSummary>, Error>;
    fn package(&self, id: &PackageId) -> Result<PackageSummary, Error> {
        self.versions(&id.name)?
            .into_iter()
            .find(|package| package.id == *id)
            .ok_or_else(|| Error::MissingSource(id.clone()))
    }
    /// Summary of a locked package without downloading its source. Registries that derive
    /// checksums from archives may return `checksum` as is; `fetch_source` still verifies it.
    /// `sha256` and `download_url` are the lock's recorded values, for drift detection.
    fn locked(
        &self,
        id: &PackageId,
        checksum: &Digest,
        sha256: Option<&str>,
        download_url: Option<&str>,
    ) -> Result<PackageSummary, Error> {
        let _ = (checksum, sha256, download_url);
        self.package(id)
    }
    /// Import source bytes only if they match the expected (locked) checksum.
    fn fetch_source(
        &self,
        id: &PackageId,
        expected: &Digest,
        cas: &LocalCas,
    ) -> Result<Digest, Error>;
}

pub struct MemoryRegistry {
    name: String,
    packages: BTreeMap<PackageId, (PackageSummary, Vec<u8>)>,
}

impl MemoryRegistry {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            packages: BTreeMap::new(),
        }
    }

    pub fn add(&mut self, summary: PackageSummary, source_bytes: Vec<u8>) -> Result<(), Error> {
        let actual = Digest::of(&source_bytes);
        if actual != summary.checksum {
            return Err(Error::Checksum {
                expected: summary.checksum,
                actual,
            });
        }
        self.packages
            .insert(summary.id.clone(), (summary, source_bytes));
        Ok(())
    }
}

impl Registry for MemoryRegistry {
    fn name(&self) -> &str {
        &self.name
    }

    fn versions(&self, name: &PackageName) -> Result<Vec<PackageSummary>, Error> {
        Ok(self
            .packages
            .values()
            .filter(|(summary, _)| &summary.id.name == name)
            .map(|(summary, _)| summary.clone())
            .collect())
    }

    fn fetch_source(
        &self,
        id: &PackageId,
        expected: &Digest,
        cas: &LocalCas,
    ) -> Result<Digest, Error> {
        let (summary, bytes) = self
            .packages
            .get(id)
            .ok_or_else(|| Error::MissingSource(id.clone()))?;
        if summary.checksum != *expected {
            return Err(Error::Checksum {
                expected: *expected,
                actual: summary.checksum,
            });
        }
        cas.put_reader_expect(bytes.as_slice(), expected)?;
        Ok(summary.checksum)
    }
}

#[cfg(test)]
mod tests {
    use dorn_core::{SourceId, Version};

    use super::*;

    #[test]
    fn lists_only_matching_packages_and_checks_source_integrity() {
        let mut registry = MemoryRegistry::new("fixtures");
        let name = "zlib".parse().unwrap();
        let other = "other".parse().unwrap();
        let summary = PackageSummary {
            id: PackageId {
                name,
                version: Version::new(1, 0, 0),
                source: SourceId::default_registry(),
            },
            checksum: Digest::of(b""),
            sha256: None,
            download_url: None,
            dependencies: Vec::new(),
            features: BTreeMap::new(),
            build: Default::default(),
            language: None,
        };
        assert!(registry.versions(&summary.id.name).unwrap().is_empty());
        assert!(matches!(
            registry.add(summary.clone(), b"corrupt".to_vec()),
            Err(Error::Checksum { .. })
        ));
        registry.add(summary.clone(), Vec::new()).unwrap();
        assert_eq!(registry.versions(&summary.id.name).unwrap(), [summary]);
        assert!(registry.versions(&other).unwrap().is_empty());
    }
}
