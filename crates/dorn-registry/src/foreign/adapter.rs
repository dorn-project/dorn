//! Registry adapter over static Conan/vcpkg metadata; never executes foreign recipes.

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use dorn_cas::LocalCas;
use dorn_core::{
    DependencySpec, Digest, PackageBuild, PackageId, PackageName, PackageSummary, RegistryProtocol,
    SourceId, Version,
};
use sha2::{Sha256, Sha512, digest::DynDigest};
use ureq::Agent;
use url::Url;

use crate::{
    Error, LocalRegistry, Registry, SparseHttpRegistry, archive_response,
    local::inside,
    sparse::{http_error, is_http_url},
};

/// Upstream archive pin as published by the foreign metadata.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ForeignPin {
    Sha256(String),
    Sha512(String),
}

/// One upstream release that maps onto an existing Dorn build backend.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ForeignRelease {
    pub version: Version,
    pub url: String,
    pub pin: ForeignPin,
    pub dependencies: Vec<DependencySpec>,
    pub build: PackageBuild,
}

/// Reads an index-relative metadata file; `None` means it does not exist.
pub type ReadFile<'a> = dyn Fn(&str) -> Result<Option<String>, Error> + 'a;

pub trait ForeignIndex {
    /// Lists upstream releases of `port` keyed by their foreign spelling. `Err` explains
    /// why a release cannot be used without a reviewed overlay.
    #[allow(clippy::type_complexity)]
    fn releases(
        &self,
        port: &str,
        source: &SourceId,
        read: &ReadFile<'_>,
    ) -> Result<Vec<(String, Result<ForeignRelease, String>)>, Error>;
}

enum Files {
    Local(PathBuf),
    Http(Box<SparseHttpRegistry>),
}

/// Serves `<protocol>/<port>` packages from a Conan or vcpkg metadata tree. Reviewed
/// overlay entries (a local Dorn registry) replace upstream releases of the same version.
pub struct ForeignRegistry {
    name: String,
    source: SourceId,
    namespace: String,
    files: Files,
    archives: PathBuf,
    offline: bool,
    https_only: bool,
    agent: Agent,
    overlay: Option<LocalRegistry>,
    index: Box<dyn ForeignIndex>,
    /// Metadata read once per port, so `package` pins exactly what `versions` listed.
    releases: RefCell<BTreeMap<String, Releases>>,
}

type Releases = Vec<(String, Result<ForeignRelease, String>)>;

impl ForeignRegistry {
    /// `index` is a directory, a `file://` URL, or an HTTPS base of the metadata tree.
    pub fn open(
        source: SourceId,
        index: &str,
        cache: &Path,
        offline: bool,
        overlay: Option<LocalRegistry>,
        adapter: Box<dyn ForeignIndex>,
    ) -> Result<Self, Error> {
        Self::new(source, index, cache, offline, overlay, adapter, true)
    }

    fn new(
        source: SourceId,
        index: &str,
        cache: &Path,
        offline: bool,
        overlay: Option<LocalRegistry>,
        adapter: Box<dyn ForeignIndex>,
        https_only: bool,
    ) -> Result<Self, Error> {
        let SourceId::Registry {
            protocol: protocol @ (RegistryProtocol::Conan | RegistryProtocol::Vcpkg),
            ..
        } = &source
        else {
            return Err(Error::Index(format!(
                "not a Conan or vcpkg registry: {source}"
            )));
        };
        let namespace = protocol.to_string();
        let files = if index.starts_with("http://") || index.starts_with("https://") {
            Files::Http(Box::new(SparseHttpRegistry::new(
                index,
                source.clone(),
                cache,
                offline,
                https_only,
            )?))
        } else {
            let root = if index.starts_with("file://") {
                Url::parse(index)
                    .ok()
                    .and_then(|url| url.to_file_path().ok())
                    .ok_or_else(|| Error::Index(format!("invalid registry file URL: {index}")))?
            } else {
                PathBuf::from(index)
            };
            Files::Local(fs::canonicalize(root)?)
        };
        Ok(Self {
            name: index.into(),
            source,
            namespace,
            files,
            archives: cache.join("foreign-archives"),
            offline,
            https_only,
            agent: Agent::config_builder()
                .https_only(https_only)
                .http_status_as_error(false)
                .timeout_global(Some(Duration::from_secs(600)))
                .build()
                .new_agent(),
            overlay,
            index: adapter,
            releases: RefCell::default(),
        })
    }

    fn read(&self, relative: &str) -> Result<Option<String>, Error> {
        // Plain segments only, so neither a filesystem path nor a URL join leaves the tree.
        let plain = relative.split('/').all(|segment| {
            !matches!(segment, "" | "." | "..") && !segment.contains(['\\', ':', '%', '?', '#'])
        });
        if !plain || SourceId::path(relative).is_err() {
            return Err(Error::Index(format!("invalid metadata path: {relative}")));
        }
        match &self.files {
            Files::Http(http) => http.metadata(relative),
            Files::Local(root) => match inside(root, relative)
                .and_then(|path| fs::read_to_string(path).map_err(Error::from))
            {
                Ok(text) => Ok(Some(text)),
                Err(Error::Io(error)) if error.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(Error::Io(error)) if error.kind() == io::ErrorKind::InvalidData => {
                    Err(Error::Index(format!("{relative} is not UTF-8")))
                }
                Err(error) => Err(error),
            },
        }
    }

    fn port<'a>(&self, name: &'a PackageName) -> Option<&'a str> {
        (name.namespace() == Some(self.namespace.as_str())).then(|| name.leaf())
    }

    #[allow(clippy::type_complexity)]
    fn releases(&self, port: &str) -> Result<Releases, Error> {
        if let Some(releases) = self.releases.borrow().get(port) {
            return Ok(releases.clone());
        }
        let releases = self
            .index
            .releases(port, &self.source, &|path| self.read(path))?;
        self.releases
            .borrow_mut()
            .insert(port.into(), releases.clone());
        Ok(releases)
    }

    /// Upstream releases that static metadata cannot describe, with reasons; reviewed
    /// overlay versions replace them in `versions`.
    pub fn unsupported(&self, name: &PackageName) -> Result<Vec<String>, Error> {
        let Some(port) = self.port(name) else {
            return Ok(Vec::new());
        };
        Ok(self
            .releases(port)?
            .into_iter()
            .filter_map(|(spelling, release)| {
                release
                    .err()
                    .map(|reason| format!("{name} {spelling}: {reason}"))
            })
            .collect())
    }

    fn overlay(&self, name: &PackageName) -> Result<Vec<PackageSummary>, Error> {
        let Some(overlay) = &self.overlay else {
            return Ok(Vec::new());
        };
        Ok(overlay
            .versions(name)?
            .into_iter()
            .map(|summary| self.rebase(overlay, summary))
            .collect())
    }

    /// Presents an overlay summary under the foreign source ID.
    fn rebase(&self, overlay: &LocalRegistry, mut summary: PackageSummary) -> PackageSummary {
        summary.id.source = self.source.clone();
        for dep in &mut summary.dependencies {
            if dep.source == *overlay.source() {
                dep.source = self.source.clone();
            }
        }
        summary
    }

    /// Removes archives cached under `cache` that are over an hour old and whose BLAKE3 digest
    /// is not `marked`; returns their count and size. Call with the exclusive CAS GC lock held.
    pub fn sweep_archives(
        cache: &Path,
        marked: &BTreeSet<Digest>,
        dry_run: bool,
    ) -> Result<(usize, u64), Error> {
        let entries = match fs::read_dir(cache.join("foreign-archives")) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok((0, 0)),
            Err(error) => return Err(error.into()),
        };
        let now = SystemTime::now();
        let (mut count, mut bytes) = (0, 0);
        for entry in entries {
            let entry = entry?;
            let metadata = entry.metadata()?;
            if !metadata.is_file()
                || now.duration_since(metadata.modified()?).unwrap_or_default()
                    < Duration::from_secs(3600)
                || marked.contains(&Digest::copy(fs::File::open(entry.path())?, io::sink())?)
            {
                continue;
            }
            if !dry_run {
                fs::remove_file(entry.path())?;
            }
            count += 1;
            bytes += metadata.len();
        }
        Ok((count, bytes))
    }

    /// Verifies the foreign pin and returns the cached archive path and its BLAKE3 digest.
    fn archive(&self, release: &ForeignRelease) -> Result<(PathBuf, Digest), Error> {
        let (algorithm, hex) = checked_pin(&release.pin).map_err(Error::Index)?;
        let path = self.archives.join(format!("{algorithm}-{hex}"));
        match fs::File::open(&path) {
            Ok(file) => return Ok((path, pinned_copy(file, io::sink(), &release.pin)?)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        if self.offline {
            return Err(Error::Offline(release.url.clone()));
        }
        let url = Url::parse(&release.url)
            .ok()
            .filter(|url| is_http_url(url, self.https_only) && url.fragment().is_none())
            .ok_or_else(|| Error::Index(format!("expected HTTPS archive URL: {}", release.url)))?;
        let response = self
            .agent
            .get(url.as_str())
            .call()
            .map_err(|error| http_error(&url, error))?;
        if response.status().as_u16() != 200 {
            return Err(http_error(&url, response.status()));
        }
        fs::create_dir_all(&self.archives)?;
        let mut temp = tempfile::NamedTempFile::new_in(&self.archives)?;
        let digest = pinned_copy(
            archive_response::reader(response, url.as_str())?,
            temp.as_file_mut(),
            &release.pin,
        )
        .map_err(|error| http_error(&url, error))?;
        temp.persist(&path).map_err(|error| error.error)?;
        Ok((path, digest))
    }

    fn summary(
        &self,
        name: &PackageName,
        release: ForeignRelease,
        checksum: Digest,
    ) -> PackageSummary {
        PackageSummary {
            id: PackageId {
                name: name.clone(),
                version: release.version,
                source: self.source.clone(),
            },
            checksum,
            sha256: match release.pin {
                ForeignPin::Sha256(hex) => Some(hex.to_ascii_lowercase()),
                ForeignPin::Sha512(_) => None,
            },
            download_url: Some(release.url),
            dependencies: release.dependencies,
            features: BTreeMap::new(),
            build: release.build,
            language: None,
        }
    }
}

fn pinned_copy(
    reader: impl io::Read,
    sink: impl io::Write,
    pin: &ForeignPin,
) -> Result<Digest, Error> {
    struct Tee<'a, R>(R, &'a mut dyn DynDigest);
    impl<R: io::Read> io::Read for Tee<'_, R> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let count = self.0.read(buf)?;
            self.1.update(&buf[..count]);
            Ok(count)
        }
    }
    let (mut hash, expected, algorithm): (Box<dyn DynDigest>, _, _) = match pin {
        ForeignPin::Sha256(hex) => (Box::new(Sha256::default()), hex, "SHA-256"),
        ForeignPin::Sha512(hex) => (Box::new(Sha512::default()), hex, "SHA-512"),
    };
    let digest = Digest::copy(Tee(reader, &mut *hash), sink)?;
    let actual: String = hash
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if !actual.eq_ignore_ascii_case(expected) {
        return Err(Error::Index(format!(
            "foreign archive {algorithm} mismatch: expected {expected}, got {actual}"
        )));
    }
    Ok(digest)
}

/// Overlays replace upstream releases regardless of build metadata (vcpkg `+port.N`).
fn same_release(a: &Version, b: &Version) -> bool {
    (a.major, a.minor, a.patch, &a.pre) == (b.major, b.minor, b.patch, &b.pre)
}

fn checked_pin(pin: &ForeignPin) -> Result<(&'static str, String), String> {
    let (algorithm, hex, length) = match pin {
        ForeignPin::Sha256(hex) => ("sha256", hex, 64),
        ForeignPin::Sha512(hex) => ("sha512", hex, 128),
    };
    if hex.len() != length || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(format!("invalid {algorithm} pin"));
    }
    Ok((algorithm, hex.to_ascii_lowercase()))
}

impl ForeignRegistry {
    fn overlay_package(&self, id: &PackageId) -> Result<Option<PackageSummary>, Error> {
        let Some(overlay) = &self.overlay else {
            return Ok(None);
        };
        // Exact lookup so yanked overlay releases still serve existing locks.
        let overlay_id = PackageId {
            source: overlay.source().clone(),
            ..id.clone()
        };
        match overlay.package(&overlay_id) {
            Ok(summary) => Ok(Some(self.rebase(overlay, summary))),
            Err(Error::MissingSource(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn release(&self, id: &PackageId) -> Result<ForeignRelease, Error> {
        if id.source != self.source {
            return Err(Error::MissingSource(id.clone()));
        }
        let port = self
            .port(&id.name)
            .ok_or_else(|| Error::MissingSource(id.clone()))?;
        self.releases(port)?
            .into_iter()
            .filter_map(|(_, release)| release.ok())
            .find(|release| release.version == id.version)
            .ok_or_else(|| Error::MissingSource(id.clone()))
    }
}

impl Registry for ForeignRegistry {
    fn name(&self) -> &str {
        &self.name
    }

    fn versions(&self, name: &PackageName) -> Result<Vec<PackageSummary>, Error> {
        let Some(port) = self.port(name) else {
            return Ok(Vec::new());
        };
        let mut packages: BTreeMap<_, _> = self
            .overlay(name)?
            .into_iter()
            .map(|summary| (summary.id.version.clone(), summary))
            .collect();
        let overlaid = match &self.overlay {
            Some(overlay) => overlay.versions_with_yanked(name)?,
            None => Vec::new(),
        };
        let releases = match self.releases(port) {
            Err(Error::Offline(_)) if !packages.is_empty() => Vec::new(),
            releases => releases?,
        };
        for (_, release) in releases {
            let release = match release {
                Ok(release)
                    if overlaid
                        .iter()
                        .any(|version| same_release(version, &release.version)) =>
                {
                    continue;
                }
                Ok(release) => release,
                Err(_) => continue,
            };
            let Ok((algorithm, hex)) = checked_pin(&release.pin) else {
                continue;
            };
            // Stand-in until `package` downloads the archive; a lock that kept it fails `fetch_source`.
            let checksum = Digest::of(format!("dorn-foreign-pin:{algorithm}:{hex}").as_bytes());
            if packages.contains_key(&release.version) {
                continue;
            }
            packages.insert(
                release.version.clone(),
                self.summary(name, release, checksum),
            );
        }
        // Unusable releases stay out of the listing so the solver can pick older ones;
        // `unsupported` reports why.
        Ok(packages.into_values().collect())
    }

    /// Downloads (or reuses the cached) archive, verifies its pin, and reports its BLAKE3.
    fn package(&self, id: &PackageId) -> Result<PackageSummary, Error> {
        if id.source != self.source {
            return Err(Error::MissingSource(id.clone()));
        }
        if let Some(summary) = self.overlay_package(id)? {
            return Ok(summary);
        }
        let release = self.release(id)?;
        let (_, checksum) = self.archive(&release)?;
        Ok(self.summary(&id.name, release, checksum))
    }

    fn locked(
        &self,
        id: &PackageId,
        checksum: &Digest,
        sha256: Option<&str>,
        download_url: Option<&str>,
    ) -> Result<PackageSummary, Error> {
        if id.source != self.source {
            return Err(Error::MissingSource(id.clone()));
        }
        let summary = match self.overlay_package(id)? {
            Some(summary) => summary,
            None => self.summary(&id.name, self.release(id)?, *checksum),
        };
        // shortcut: vcpkg SHA-512 pins aren't in the lock, so only source builds catch a replaced archive behind an unchanged URL; record the pin if locks gain a field for it.
        if summary.sha256.as_deref() != sha256 || summary.download_url.as_deref() != download_url {
            return Err(Error::Relock(Box::new(id.clone())));
        }
        Ok(summary)
    }

    fn fetch_source(
        &self,
        id: &PackageId,
        expected: &Digest,
        cas: &LocalCas,
    ) -> Result<Digest, Error> {
        if id.source != self.source {
            return Err(Error::MissingSource(id.clone()));
        }
        if cas.contains(expected) {
            cas.verify(expected)?;
            return Ok(*expected);
        }
        if let (Some(overlay), Some(_)) = (&self.overlay, self.overlay_package(id)?) {
            let overlay_id = PackageId {
                source: overlay.source().clone(),
                ..id.clone()
            };
            return overlay.fetch_source(&overlay_id, expected, cas);
        }
        let (path, actual) = self.archive(&self.release(id)?)?;
        if actual != *expected {
            return Err(Error::Checksum {
                expected: *expected,
                actual,
            });
        }
        cas.put_reader_expect(fs::File::open(path)?, expected)?;
        Ok(*expected)
    }
}

#[cfg(test)]
mod tests;
