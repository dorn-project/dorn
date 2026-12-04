use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    path::Path,
};

use boba_core::{PackageId, RegistryProtocol, SourceId};
use boba_lockfile::Lockfile;
use boba_manifest::Manifest;
use boba_registry::{LocalRegistry, SparseHttpRegistry};
use boba_resolver::{PubGrubSolver, Registries, ResolveRequest, Solver, VersionPolicy};

use crate::{Error, paths::CachePaths};

pub(crate) fn run(
    manifest_path: &Path,
    locked: bool,
    paths: Option<&CachePaths>,
    offline: bool,
) -> Result<(), Error> {
    let manifest = Manifest::from_path(manifest_path)?;
    let dir = project_dir(manifest_path);
    let lock_path = dir.join("boba.lock");
    let io_error = |action, source| Error::Io {
        action,
        path: lock_path.clone(),
        source,
    };
    let previous = match fs::read_to_string(&lock_path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(io_error("read", error)),
    };
    let old_lock = previous.as_deref().map(Lockfile::from_str).transpose()?;
    let (registries, aliases) = registries(&manifest, dir, paths, offline)?;
    let policy = if old_lock.is_some() {
        VersionPolicy::PreferLocked
    } else {
        VersionPolicy::Newest
    };
    let request = ResolveRequest {
        roots: manifest
            .dependencies()
            .into_iter()
            .map(|mut dep| {
                if let Some(source) = aliases.get(&dep.source) {
                    dep.source = source.clone();
                }
                dep
            })
            .collect(),
        root: PackageId {
            name: manifest.package.name,
            version: manifest.package.version,
            source: SourceId::path(".")?,
        },
        targets: manifest.package.targets,
        locked: old_lock,
        policy,
    };
    let updated = PubGrubSolver.solve(&request, &registries)?.to_string()?;
    if previous.as_deref() == Some(&updated) {
        return Ok(());
    }
    if locked {
        return Err(Error::LockWouldChange(lock_path));
    }
    let mut temp =
        tempfile::NamedTempFile::new_in(dir).map_err(|error| io_error("stage", error))?;
    temp.write_all(updated.as_bytes())
        .map_err(|error| io_error("stage", error))?;
    temp.persist(&lock_path)
        .map_err(|error| io_error("replace", error.error))?;
    Ok(())
}

pub(super) fn project_dir(manifest_path: &Path) -> &Path {
    manifest_path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

pub(super) fn registries(
    manifest: &Manifest,
    dir: &Path,
    paths: Option<&CachePaths>,
    offline: bool,
) -> Result<(Registries, BTreeMap<SourceId, SourceId>), Error> {
    let mut locations = std::collections::BTreeMap::new();
    for (alias, index) in &manifest.registry_indexes {
        let source = &manifest.registries[alias];
        if matches!(locations.insert(source, index), Some(previous) if previous != index) {
            return Err(Error::RegistryConfig(format!(
                "conflicting index locations for {source}"
            )));
        }
    }
    let mut registries = Registries::new();
    let mut aliases = BTreeMap::new();
    for source in manifest.registries.values() {
        let SourceId::Registry {
            protocol: RegistryProtocol::Boba,
            url,
        } = source
        else {
            continue;
        };
        if registries.contains_key(source) || aliases.contains_key(source) {
            continue;
        }
        let index = locations
            .get(source)
            .map_or(url.as_str(), |index| index.as_str());
        if index.starts_with("http://") || index.starts_with("https://") {
            let Some(paths) = paths else {
                if source == &SourceId::default_registry() && !locations.contains_key(source) {
                    continue;
                }
                return Err(Error::MissingCache);
            };
            registries.insert(
                source.clone(),
                Box::new(SparseHttpRegistry::open(
                    index,
                    source.clone(),
                    &paths.root.join("registry"),
                    offline,
                )?),
            );
        } else {
            let root = if index.starts_with("file://") {
                url::Url::parse(index)
                    .ok()
                    .and_then(|url| url.to_file_path().ok())
                    .ok_or_else(|| {
                        Error::RegistryConfig(format!("invalid registry file URL: {index}"))
                    })?
            } else if index.contains("://") {
                return Err(Error::RegistryConfig(format!(
                    "unsupported registry location: {index}"
                )));
            } else {
                dir.join(index)
            };
            let local = LocalRegistry::open(root)?;
            if locations.contains_key(source) && local.source() != source {
                return Err(Error::RegistryConfig(format!(
                    "index {index:?} identifies as {}, expected {source}",
                    local.source()
                )));
            }
            if local.source() != source {
                aliases.insert(source.clone(), local.source().clone());
            }
            registries.insert(local.source().clone(), Box::new(local));
        }
    }
    Ok((registries, aliases))
}
