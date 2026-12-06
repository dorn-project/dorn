//! Git registry v1 snapshots read from a local bare partial clone.
//! `dorn-index` owns the wire format; this adapter owns transport and lazy reads.

use std::{
    cell::RefCell,
    collections::BTreeMap,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    rc::Rc,
};

use dorn_cas::LocalCas;
use dorn_core::{
    DependencySpec, Digest, PackageBuild, PackageId, PackageName, PackageSummary, SourceId,
};
use dorn_index::{
    GitOid, MANIFEST_PATH, Manifest, PackageIndex, Release, SourcePin, package_index_path,
    release_dir, verify_blob,
};
use fs2::FileExt;
use sha2::{Digest as _, Sha256, Sha512};

use crate::{Error, Registry};

const MAX_METADATA_BYTES: u64 = 64 << 20;

/// Local transport policy for one Git registry; never read from a lockfile.
#[derive(Clone, Debug)]
pub struct GitRegistryConfig {
    /// The exact HTTPS identity recorded in every manifest.
    pub identity: String,
    /// Git URL or local path to fetch from.
    pub location: String,
    pub reference: String,
}

/// Verified `recipe.toml` bytes, if any, and ordered patch bytes.
pub type Sidecars = (Option<Vec<u8>>, Vec<Vec<u8>>);

/// A pinned snapshot as recorded by lockfiles.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GitSnapshot {
    pub revision: String,
    pub manifest: Digest,
}

struct Loaded {
    snapshot: GitSnapshot,
    manifest: Manifest,
}

pub struct GitRegistry {
    source: SourceId,
    config: GitRegistryConfig,
    dir: PathBuf,
    offline: bool,
    pin: Option<GitSnapshot>,
    loaded: RefCell<Option<Rc<Loaded>>>,
    shards: RefCell<BTreeMap<PackageName, Rc<PackageIndex>>>,
}

fn invalid(error: impl std::fmt::Display) -> Error {
    Error::Index(error.to_string())
}

impl GitRegistry {
    /// Opens lazily: no Git command runs until metadata is first needed. With `pin`, every
    /// read replays that locked commit; without it, the first read reads the configured head.
    pub fn open(
        source: SourceId,
        mut config: GitRegistryConfig,
        cache_root: &Path,
        offline: bool,
        pin: Option<GitSnapshot>,
    ) -> Result<Self, Error> {
        if !matches!(&source, SourceId::Registry { url, .. } if *url == config.identity) {
            return Err(invalid(format!(
                "Git registry {source} does not match identity {}",
                config.identity
            )));
        }
        config.location = if config.location.contains("://") {
            let location = url::Url::parse(&config.location).map_err(invalid)?;
            if !matches!(location.scheme(), "https" | "ssh" | "file") {
                return Err(invalid(format!(
                    "Git registry transport '{}' is not allowed; use HTTPS, SSH, or a local file",
                    location.scheme()
                )));
            }
            location.into()
        } else {
            // The mirror need not exist when replaying a cached snapshot offline.
            std::path::absolute(&config.location)?
                .to_str()
                .ok_or_else(|| invalid("Git registry path is not UTF-8"))?
                .to_owned()
        };
        let key = Digest::of(
            format!(
                "{}\0{}\0{}",
                config.identity, config.reference, config.location
            )
            .as_bytes(),
        )
        .hex();
        Ok(Self {
            source,
            config,
            dir: cache_root.join("git").join(&key[..32]),
            offline,
            pin,
            loaded: RefCell::new(None),
            shards: RefCell::new(BTreeMap::new()),
        })
    }

    pub fn source(&self) -> &SourceId {
        &self.source
    }

    /// The exact snapshot every answer of this adapter comes from.
    pub fn snapshot(&self) -> Result<GitSnapshot, Error> {
        Ok(self.load()?.snapshot.clone())
    }

    /// The exact release, including yanked ones, from the pinned snapshot.
    pub fn release(&self, id: &PackageId) -> Result<Release, Error> {
        if id.source != self.source {
            return Err(Error::MissingSource(id.clone()));
        }
        self.shard(&id.name)?
            .and_then(|shard| {
                shard
                    .versions
                    .iter()
                    .find(|release| release.version == id.version)
                    .cloned()
            })
            .ok_or_else(|| Error::MissingSource(id.clone()))
    }

    /// The authenticated recipe sidecar and ordered patches for a release.
    pub fn sidecars(&self, id: &PackageId) -> Result<Sidecars, Error> {
        let release = self.release(id)?;
        let revision = self.load()?.snapshot.revision.clone();
        let dir = release_dir(&id.name, &id.version);
        let read = |path: String, digest: &Digest| {
            let bytes = self.blob(&revision, &path)?;
            verify_blob(&bytes, digest)
                .map_err(|_| Error::Index(format!("{path} does not match its registry digest")))?;
            Ok::<_, Error>(bytes)
        };
        let recipe = release
            .build
            .recipe
            .as_ref()
            .map(|digest| read(format!("{dir}/recipe.toml"), digest))
            .transpose()?;
        let patches = release
            .build
            .patches
            .iter()
            .enumerate()
            .map(|(index, digest)| read(format!("{dir}/patches/{:04}.patch", index + 1), digest))
            .collect::<Result<_, _>>()?;
        Ok((recipe, patches))
    }

    fn command(&self, args: &[&str]) -> Command {
        self.command_at(&self.dir, args, self.offline)
    }

    fn command_at(&self, dir: &Path, args: &[&str], offline: bool) -> Command {
        let mut command = Command::new("git");
        command
            .arg("--git-dir")
            .arg(dir.join("repo.git"))
            // The cache directory may be user-chosen; never run hooks found in it.
            .args(["-c", "core.hooksPath=/dev/null"])
            .env("GIT_TERMINAL_PROMPT", "0");
        if offline {
            // The protocol allowlist also blocks lazy fetches on Git older than 2.45.
            command
                .env("GIT_ALLOW_PROTOCOL", "")
                .env("GIT_NO_LAZY_FETCH", "1");
        } else {
            command.env("GIT_ALLOW_PROTOCOL", "https:ssh:file");
        }
        command.args(args);
        command
    }

    fn git(&self, args: &[&str]) -> Result<Vec<u8>, Error> {
        let output = self.command(args).output()?;
        if output.status.success() {
            Ok(output.stdout)
        } else {
            Err(git_error(args, &output.stderr))
        }
    }

    fn init(&self) -> Result<(), Error> {
        let repo = self.dir.join("repo.git");
        if !repo.exists() {
            fs::create_dir_all(&self.dir)?;
            let staged = tempfile::tempdir_in(&self.dir)?;
            let status = Command::new("git")
                .args(["init", "--quiet", "--bare", "--object-format=sha256"])
                .arg(staged.path())
                .status()?;
            if !status.success() {
                return Err(Error::Git("git init --object-format=sha256 failed".into()));
            }
            fs::rename(staged.keep(), &repo)?;
            for (key, value) in [("gc.auto", "0"), ("core.logAllRefUpdates", "false")] {
                self.git(&["config", key, value])?;
            }
        }
        let format = self.git(&["rev-parse", "--show-object-format"])?;
        if format.trim_ascii() != b"sha256" {
            return Err(Error::Git(
                "registry cache is not a SHA-256 repository".into(),
            ));
        }
        if self.git(&["remote", "get-url", "origin"]).is_err() {
            self.git(&["remote", "add", "origin", &self.config.location])?;
        } else {
            self.git(&["remote", "set-url", "origin", &self.config.location])?;
        }
        Ok(())
    }

    /// Fetches only the tip commit and trees; package shards and sidecars are blobs
    /// fetched lazily on first read.
    fn fetch(&self, refspec: &str) -> Result<(), Error> {
        self.git(&[
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-write-fetch-head",
            "--depth=1",
            "--filter=blob:none",
            "origin",
            refspec,
        ])
        .map(drop)
    }

    /// Reads unauthenticated metadata with a size cap so a mirror cannot exhaust memory.
    fn blob(&self, revision: &str, path: &str) -> Result<Vec<u8>, Error> {
        if self.offline && self.pin.is_some() {
            let missing = match self.blob_at(&self.dir, revision, path, true) {
                Err(error @ Error::Offline(_)) => error,
                result => return result,
            };
            let Some(parent) = self.dir.parent() else {
                return Err(missing);
            };
            let caches = match fs::read_dir(parent) {
                Ok(caches) => caches,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Err(missing),
                Err(error) => return Err(error.into()),
            };
            // Every pinned read names the exact commit; replay verifies the registry identity
            // and locked manifest digest, and callers verify the manifest's blob digests.
            for cache in caches {
                let dir = cache?.path();
                if dir != self.dir && dir.join("repo.git").is_dir() {
                    match self.blob_at(&dir, revision, path, true) {
                        Err(Error::Offline(_)) => continue,
                        result => return result,
                    }
                }
            }
            return Err(missing);
        }
        self.blob_at(&self.dir, revision, path, self.offline)
    }

    fn blob_at(
        &self,
        dir: &Path,
        revision: &str,
        path: &str,
        offline: bool,
    ) -> Result<Vec<u8>, Error> {
        let spec = format!("{revision}^{{commit}}:{path}");
        let args = ["cat-file", "blob", spec.as_str()];
        let mut child = self
            .command_at(dir, &args, offline)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut bytes = Vec::new();
        child
            .stdout
            .take()
            .expect("piped stdout")
            .take(MAX_METADATA_BYTES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_METADATA_BYTES {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Error::Git(format!(
                "{path} at {revision} exceeds {MAX_METADATA_BYTES} bytes"
            )));
        }
        let output = child.wait_with_output()?;
        if output.status.success() {
            Ok(bytes)
        } else if offline {
            Err(Error::Offline(format!(
                "{path} at {revision} is not cached"
            )))
        } else {
            Err(git_error(&args, &output.stderr))
        }
    }

    fn load(&self) -> Result<Rc<Loaded>, Error> {
        if let Some(loaded) = &*self.loaded.borrow() {
            return Ok(Rc::clone(loaded));
        }
        let loaded = Rc::new(match self.pin.clone() {
            Some(pin) => self.replay(pin)?,
            None => self.update()?,
        });
        *self.loaded.borrow_mut() = Some(Rc::clone(&loaded));
        Ok(loaded)
    }

    fn manifest(&self, revision: &str) -> Result<Manifest, Error> {
        let manifest = Manifest::parse(&self.blob(revision, MANIFEST_PATH)?).map_err(invalid)?;
        if manifest.registry != self.config.identity {
            return Err(invalid(dorn_index::Error::RegistryIdentity));
        }
        Ok(manifest)
    }

    fn state_lock(&self) -> Result<fs::File, Error> {
        fs::create_dir_all(&self.dir)?;
        let file = fs::File::create(self.dir.join(".lock"))?;
        file.lock_exclusive()?;
        Ok(file)
    }

    fn update(&self) -> Result<Loaded, Error> {
        let _guard = self.state_lock()?;
        self.init()?;
        // Fetched heads stay candidates until validated; offline reuses the accepted head.
        let head = if self.offline {
            "refs/dorn/head"
        } else {
            self.fetch(&format!("+{}:refs/dorn/candidate", self.config.reference))?;
            "refs/dorn/candidate"
        };
        let revision = self
            .git(&[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{head}^{{commit}}"),
            ])
            .map_err(|_| Error::Offline(format!("no cached head for {}", self.config.identity)))?;
        let revision: GitOid = String::from_utf8_lossy(revision.trim_ascii())
            .parse()
            .map_err(invalid)?;
        let manifest = self.manifest(&revision.to_string())?;
        let snapshot = GitSnapshot {
            revision: revision.to_string(),
            manifest: manifest.digest().map_err(invalid)?,
        };
        self.retain(&snapshot)?;
        self.git(&["update-ref", "refs/dorn/head", &snapshot.revision])?;
        Ok(Loaded { snapshot, manifest })
    }

    /// Locked replay checks the exact commit, registry identity and manifest digest.
    fn replay(&self, pin: GitSnapshot) -> Result<Loaded, Error> {
        let revision: GitOid = pin.revision.parse().map_err(invalid)?;
        let commit = format!("{revision}^{{commit}}");
        if !self.offline {
            let _guard = self.state_lock()?;
            self.init()?;
            if self.git(&["cat-file", "-e", &commit]).is_err() {
                let pinned = format!("+{revision}:refs/dorn/seen/{revision}");
                if self.fetch(&pinned).is_err() {
                    self.fetch(&format!("+{}:refs/dorn/candidate", self.config.reference))?;
                }
                self.git(&["cat-file", "-e", &commit]).map_err(|_| {
                    Error::Git(format!("locked registry commit {revision} is unavailable"))
                })?;
            }
        }
        let manifest = self.manifest(&pin.revision)?;
        if manifest.digest().map_err(invalid)? != pin.manifest {
            return Err(invalid(format!(
                "registry commit {revision} does not match the locked manifest digest"
            )));
        }
        if !self.offline {
            self.retain(&pin)?;
        }
        Ok(Loaded {
            snapshot: pin,
            manifest,
        })
    }

    /// Keeps the commit reachable for later lock replay.
    fn retain(&self, snapshot: &GitSnapshot) -> Result<(), Error> {
        let revision = &snapshot.revision;
        self.git(&[
            "update-ref",
            &format!("refs/dorn/seen/{revision}"),
            revision,
        ])?;
        Ok(())
    }

    fn shard(&self, name: &PackageName) -> Result<Option<Rc<PackageIndex>>, Error> {
        if let Some(shard) = self.shards.borrow().get(name) {
            return Ok(Some(Rc::clone(shard)));
        }
        let loaded = self.load()?;
        if !loaded.manifest.packages.contains_key(name) {
            return Ok(None);
        }
        let bytes = self.blob(&loaded.snapshot.revision, &package_index_path(name))?;
        let shard = Rc::new(
            loaded
                .manifest
                .verify_package(name, &bytes)
                .map_err(invalid)?,
        );
        self.shards
            .borrow_mut()
            .insert(name.clone(), Rc::clone(&shard));
        Ok(Some(shard))
    }

    fn summary(&self, name: &PackageName, release: &Release) -> PackageSummary {
        let mut options = release.build.options.clone();
        // Sidecars change the staged tree, so they key builds for lock planning and build alike.
        let mut sidecars = format!(
            "strip={};recipe={};patches={}",
            release.source.strip_components,
            release
                .build
                .recipe
                .map(|digest| digest.to_string())
                .unwrap_or_default(),
            release
                .build
                .patches
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(",")
        );
        if let Some(path) = &release.build.source_subdir {
            sidecars.push_str(";source_subdir=");
            sidecars.push_str(path);
        }
        options.insert("dorn.git-sidecars".into(), sidecars);
        PackageSummary {
            id: PackageId {
                name: name.clone(),
                version: release.version.clone(),
                source: self.source.clone(),
            },
            checksum: release.source.blake3,
            sha256: release.source.sha256.clone(),
            download_url: Some(release.source.url.clone()),
            dependencies: release
                .dependencies
                .iter()
                .map(|dep| DependencySpec {
                    name: dep.name.clone(),
                    source: dep.source.clone().unwrap_or_else(|| self.source.clone()),
                    cfg: dep.cfg.clone(),
                    req: dep.req.clone(),
                    features: dep.features.clone(),
                    optional: dep.optional,
                    default_features: dep.default_features,
                })
                .collect(),
            features: release.features.clone(),
            build: PackageBuild {
                backend: release.build.backend.as_str().into(),
                options,
            },
            language: release.metadata.language.clone(),
        }
    }

    fn download(&self, url: &str, sink: &mut fs::File) -> Result<(), Error> {
        let http = |message: String| Error::Http {
            url: url.into(),
            message,
        };
        let agent = ureq::Agent::config_builder()
            .https_only(true)
            .http_status_as_error(false)
            .build()
            .new_agent();
        let response = agent
            .get(url)
            .call()
            .map_err(|error| http(error.to_string()))?;
        if response.status() != 200 {
            return Err(http(format!("HTTP {}", response.status())));
        }
        io::copy(&mut response.into_body().into_reader(), sink)?;
        Ok(())
    }
}

/// Requires the archive bytes to match BLAKE3 and every present upstream pin.
fn git_error(args: &[&str], stderr: &[u8]) -> Error {
    Error::Git(format!(
        "git {}: {}",
        args.join(" "),
        String::from_utf8_lossy(stderr).trim()
    ))
}

pub fn verify_archive(reader: impl Read, pin: &SourcePin) -> Result<(), Error> {
    struct Tee<R>(R, Sha256, Sha512);
    impl<R: Read> Read for Tee<R> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let count = self.0.read(buf)?;
            self.1.update(&buf[..count]);
            self.2.update(&buf[..count]);
            Ok(count)
        }
    }
    let mut tee = Tee(reader, Sha256::default(), Sha512::default());
    let actual = Digest::copy(&mut tee, io::sink())?;
    if actual != pin.blake3 {
        return Err(Error::Checksum {
            expected: pin.blake3,
            actual,
        });
    }
    let hex = |bytes: &[u8]| {
        bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    for (algorithm, expected, actual) in [
        ("SHA-256", &pin.sha256, hex(&tee.1.finalize())),
        ("SHA-512", &pin.sha512, hex(&tee.2.finalize())),
    ] {
        if expected
            .as_ref()
            .is_some_and(|expected| *expected != actual)
        {
            return Err(Error::Index(format!(
                "archive {algorithm} mismatch: expected {}, got {actual}",
                expected.as_deref().unwrap_or_default()
            )));
        }
    }
    Ok(())
}

impl Registry for GitRegistry {
    fn name(&self) -> &str {
        &self.config.identity
    }

    fn versions(&self, name: &PackageName) -> Result<Vec<PackageSummary>, Error> {
        Ok(self
            .shard(name)?
            .map(|shard| {
                shard
                    .versions
                    .iter()
                    .filter(|release| !release.yanked)
                    .map(|release| self.summary(name, release))
                    .collect()
            })
            .unwrap_or_default())
    }

    fn package(&self, id: &PackageId) -> Result<PackageSummary, Error> {
        let release = self.release(id)?;
        Ok(self.summary(&id.name, &release))
    }

    fn locked(
        &self,
        id: &PackageId,
        checksum: &Digest,
        sha256: Option<&str>,
        download_url: Option<&str>,
    ) -> Result<PackageSummary, Error> {
        let summary = self.package(id)?;
        if summary.checksum != *checksum
            || summary.sha256.as_deref() != sha256
            || summary.download_url.as_deref() != download_url
        {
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
        let pin = self.release(id)?.source;
        if pin.blake3 != *expected {
            return Err(Error::Checksum {
                expected: *expected,
                actual: pin.blake3,
            });
        }
        if cas.contains(expected) {
            verify_archive(fs::File::open(cas.path(expected))?, &pin)?;
            return Ok(*expected);
        }
        if self.offline {
            return Err(Error::Offline(format!("{id:?} ({expected})")));
        }
        let mut staged = tempfile::tempfile_in(cas.root())?;
        self.download(&pin.url, &mut staged)?;
        let reader = || -> Result<_, Error> {
            let mut file = staged.try_clone()?;
            io::Seek::rewind(&mut file)?;
            Ok(file)
        };
        verify_archive(reader()?, &pin)?;
        cas.put_reader_expect(reader()?, expected)?;
        Ok(*expected)
    }
}

impl Registry for Rc<GitRegistry> {
    fn name(&self) -> &str {
        (**self).name()
    }
    fn versions(&self, name: &PackageName) -> Result<Vec<PackageSummary>, Error> {
        (**self).versions(name)
    }
    fn package(&self, id: &PackageId) -> Result<PackageSummary, Error> {
        (**self).package(id)
    }
    fn locked(
        &self,
        id: &PackageId,
        checksum: &Digest,
        sha256: Option<&str>,
        download_url: Option<&str>,
    ) -> Result<PackageSummary, Error> {
        (**self).locked(id, checksum, sha256, download_url)
    }
    fn fetch_source(
        &self,
        id: &PackageId,
        expected: &Digest,
        cas: &LocalCas,
    ) -> Result<Digest, Error> {
        (**self).fetch_source(id, expected, cas)
    }
}
