use std::{collections::BTreeMap, fs, io, path::Path, rc::Rc};

use dorn_cas::LocalCas;
use dorn_core::{Digest, PackageId, SourceId, Target};
use dorn_lockfile::Lockfile;
use dorn_registry::{GitRegistry, Registry};
use dorn_resolver::Registries;

use crate::{Error, paths::CachePaths};

use super::lock::{load_project, project_dir};

pub(crate) fn run(
    manifest_path: &Path,
    target: &Target,
    paths: &CachePaths,
    offline: bool,
) -> Result<(), Error> {
    let project = LockedProject::open(manifest_path, paths, offline)?;
    let packages = project.sources(target)?;
    let cas = LocalCas::open(&paths.cas)?;
    let _lock = cas.lock(false)?;
    super::cache::register(paths, manifest_path, &project.lock)?;
    for (package, checksum) in packages {
        project.fetch(&package, &checksum, &cas)?;
    }
    Ok(())
}

pub(super) struct LockedProject {
    pub lock: Lockfile,
    registries: Registries,
    git: BTreeMap<SourceId, Rc<GitRegistry>>,
    pub cache: Option<dorn_manifest::Cache>,
}

pub(crate) fn read_lock(manifest_path: &Path) -> Result<Lockfile, Error> {
    let path = project_dir(manifest_path).join("dorn.lock");
    let input = fs::read_to_string(&path).map_err(|source| {
        if source.kind() == io::ErrorKind::NotFound {
            Error::MissingLock(path.clone())
        } else {
            Error::Io {
                action: "read",
                path,
                source,
            }
        }
    })?;
    Ok(Lockfile::from_str(&input)?)
}

impl LockedProject {
    pub fn open(manifest_path: &Path, paths: &CachePaths, offline: bool) -> Result<Self, Error> {
        let lock = read_lock(manifest_path)?;
        let project = load_project(
            manifest_path,
            Some(paths),
            offline,
            false,
            &super::lock::git_pins(&lock),
        )?;
        Ok(Self {
            lock,
            registries: project.registries,
            git: project.git,
            cache: project.cache,
        })
    }

    pub fn sources(&self, target: &Target) -> Result<BTreeMap<PackageId, Digest>, Error> {
        let graph = self.lock.graph_for(target)?;
        // Git registry packages replay only their recorded snapshot and SHA-512 pins.
        for locked in &graph.packages {
            let pinned = self
                .lock
                .registries
                .iter()
                .any(|r| r.source == locked.source);
            let git = self.git.get(&locked.source);
            // A package pinned to a Git snapshot must not be served by another adapter.
            if git.is_none() && !pinned {
                continue;
            }
            let id = PackageId {
                name: locked.name.clone(),
                version: locked.version.clone(),
                source: locked.source.clone(),
            };
            let Some(registry) = git.filter(|_| pinned) else {
                return Err(dorn_registry::Error::Relock(Box::new(id)).into());
            };
            if registry.release(&id)?.source.sha512 != locked.sha512 {
                return Err(dorn_registry::Error::Relock(Box::new(id)).into());
            }
        }
        graph
            .packages
            .into_iter()
            .filter(|package| {
                !self
                    .lock
                    .roots
                    .iter()
                    .any(|root| root.source == package.source)
            })
            .map(|locked| {
                let package = PackageId {
                    name: locked.name.clone(),
                    version: locked.version.clone(),
                    source: locked.source.clone(),
                };
                match locked.checksum {
                    Some(checksum) => Ok((package, checksum)),
                    None => Err(Error::MissingSourceChecksum(package)),
                }
            })
            .collect()
    }

    pub fn registry(&self, package: &PackageId) -> Result<&dyn Registry, Error> {
        self.registries
            .get(&package.source)
            .map(Box::as_ref)
            .ok_or_else(|| {
                Error::RegistryConfig(format!("no registry adapter for {}", package.source))
            })
    }

    pub fn git(&self, package: &PackageId) -> Option<&GitRegistry> {
        self.git.get(&package.source).map(Rc::as_ref)
    }

    pub fn fetch(
        &self,
        package: &PackageId,
        checksum: &Digest,
        cas: &LocalCas,
    ) -> Result<(), Error> {
        // Partial clones fetch blobs lazily; warm sidecars so offline builds find them.
        if let Some(registry) = self.git(package) {
            registry.sidecars(package)?;
        }
        // Git registry archives recheck upstream SHA pins on every CAS hit, inside the adapter.
        match cas.verify(checksum) {
            Ok(()) if self.git(package).is_some() => {}
            Ok(()) => return Ok(()),
            Err(dorn_cas::Error::Io(error)) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        self.registry(package)?
            .fetch_source(package, checksum, cas)?;
        cas.verify(checksum)?;
        Ok(())
    }
}
