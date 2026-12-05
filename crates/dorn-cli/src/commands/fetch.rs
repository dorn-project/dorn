use std::{collections::BTreeMap, fs, io, path::Path};

use dorn_cas::LocalCas;
use dorn_core::{Digest, PackageId, Target};
use dorn_lockfile::Lockfile;
use dorn_registry::Registry;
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
        let project = load_project(manifest_path, Some(paths), offline, false)?;
        Ok(Self {
            lock,
            registries: project.registries,
            cache: project.cache,
        })
    }

    pub fn sources(&self, target: &Target) -> Result<BTreeMap<PackageId, Digest>, Error> {
        self.lock
            .graph_for(target)?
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

    pub fn fetch(
        &self,
        package: &PackageId,
        checksum: &Digest,
        cas: &LocalCas,
    ) -> Result<(), Error> {
        match cas.verify(checksum) {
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
