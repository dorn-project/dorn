use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs,
    io::{self, Write},
    path::Path,
};

use boba_cache::LocalBinaryCache;
use boba_cas::LocalCas;
use boba_core::{PackageId, RegistryProtocol, SourceId, Target};
use boba_lockfile::Lockfile;
use boba_manifest::{Manifest, Workspace};
use boba_planner::{JointPlanner, PlanRequest};
use boba_registry::{LocalRegistry, SparseHttpRegistry};
use boba_resolver::{
    PubGrubSolver, Registries, ResolveRequest, ResolveRoot, Solver, VersionPolicy,
};

use crate::{Error, paths::CachePaths};

use super::build::{UnitCompileCost, build_config, toolchain};

pub(crate) fn run(
    manifest_path: &Path,
    locked: bool,
    paths: Option<&CachePaths>,
    offline: bool,
    prefer_cached: Option<&Target>,
) -> Result<(), Error> {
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
    let old_lock = match previous.as_deref().map(Lockfile::from_str).transpose() {
        Err(boba_lockfile::Error::UnsupportedVersion(2)) => None,
        result => result?,
    };
    let Project {
        registries, roots, ..
    } = load_project(manifest_path, paths, offline)?;
    let policy = if old_lock.is_some() {
        VersionPolicy::PreferLocked
    } else {
        VersionPolicy::Newest
    };
    let mut request = ResolveRequest {
        roots,
        locked: old_lock,
        policy,
    };
    let updated = if let Some(target) = prefer_cached {
        request.policy = VersionPolicy::Newest;
        prefer_cached_lock(
            request,
            &registries,
            paths.ok_or(Error::MissingCache)?,
            target,
        )?
    } else {
        PubGrubSolver.solve(&request, &registries)?
    }
    .to_string()?;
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

fn prefer_cached_lock(
    mut request: ResolveRequest,
    registries: &Registries,
    paths: &CachePaths,
    target: &Target,
) -> Result<Lockfile, Error> {
    let newest = PubGrubSolver.solve(&request, registries)?;
    newest.graph_for(target)?;
    let cas = LocalCas::open(&paths.cas)?;
    let _lock = cas.lock(false)?;
    let cache = LocalBinaryCache {
        root: paths.binary_cache.clone(),
        cas: &cas,
    };
    let versions = cache
        .cached_versions()
        .map_err(boba_planner::Error::from)
        .map_err(Box::new)?;
    if versions.is_empty() {
        return Ok(newest);
    }
    request.policy = VersionPolicy::PreferVersions(versions);
    let cached = PubGrubSolver.solve(&request, registries)?;
    if cached == newest {
        return Ok(newest);
    }
    let env = boba_toolchain::ProbeEnv::from_process();
    let toolchain = toolchain(&env, target)?;
    let (_, msvc_toolset) = boba_toolchain::msvc_build_env_with_identity(env, &toolchain)?;
    let abi = toolchain.abi_profile("release", None)?;
    let candidates = [&newest, &cached]
        .into_iter()
        .map(|lock| {
            let mut configs = BTreeMap::new();
            for locked in lock.graph_for(target)?.packages {
                if lock.roots.iter().any(|root| root.source == locked.source) {
                    continue;
                }
                let package = PackageId {
                    source: locked.source.clone(),
                    name: locked.name.clone(),
                    version: locked.version.clone(),
                };
                let registry = registries
                    .get(&package.source)
                    .ok_or_else(|| boba_resolver::Error::MissingRegistry(package.source.clone()))?;
                let summary = registry.package(&package)?;
                if Some(summary.checksum) != locked.checksum {
                    return Err(boba_registry::Error::Checksum {
                        expected: locked
                            .checksum
                            .ok_or_else(|| Error::MissingSourceChecksum(package.clone()))?,
                        actual: summary.checksum,
                    }
                    .into());
                }
                configs.insert(
                    package.key(),
                    vec![build_config(
                        summary,
                        &toolchain,
                        "release",
                        msvc_toolset.as_deref(),
                    )],
                );
            }
            Ok(PlanRequest {
                lock,
                target: target.clone(),
                abi: abi.clone(),
                configs,
            })
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let best = JointPlanner
        .choose(candidates, &cache, &UnitCompileCost)
        .map_err(Box::new)?;
    Ok(best.cloned().unwrap_or(newest))
}

pub(super) fn project_dir(manifest_path: &Path) -> &Path {
    manifest_path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

pub(crate) fn workspace_manifest(manifest: &Path) -> std::path::PathBuf {
    if manifest.file_name().is_none_or(|name| name != "boba.toml") {
        return manifest.into();
    }
    let Ok(canonical) = manifest.canonicalize() else {
        return manifest.into();
    };
    for dir in project_dir(&canonical).ancestors().skip(1) {
        let candidate = dir.join("boba.toml");
        let Ok(text) = fs::read_to_string(&candidate) else {
            continue;
        };
        let Ok(mut doc) = toml::from_str::<toml::Table>(&text) else {
            continue;
        };
        let Some(workspace) = doc.remove("workspace") else {
            continue;
        };
        let Ok(workspace) = workspace.try_into::<Workspace>() else {
            continue;
        };
        if workspace.members.iter().any(|member| {
            matches!(SourceId::path(member), Ok(SourceId::Path(path)) if path != ".")
                && dir
                    .join(member)
                    .join("boba.toml")
                    .canonicalize()
                    .is_ok_and(|path| path == canonical)
        }) {
            return candidate;
        }
    }
    manifest.into()
}

pub(super) struct Project {
    pub registries: Registries,
    pub cache: Option<boba_manifest::Cache>,
    roots: Vec<ResolveRoot>,
}

pub(super) fn load_project(
    manifest_path: &Path,
    paths: Option<&CachePaths>,
    offline: bool,
) -> Result<Project, Error> {
    let read = |path: &Path| {
        fs::read_to_string(path).map_err(|source| Error::Io {
            action: "read",
            path: path.into(),
            source,
        })
    };
    let input = read(manifest_path)?;
    let doc: toml::Table = toml::from_str(&input).map_err(boba_manifest::Error::from)?;
    let dir = project_dir(manifest_path);
    let mut manifests = BTreeMap::new();
    if let Some(workspace) = doc.get("workspace") {
        let workspace: Workspace = workspace
            .clone()
            .try_into()
            .map_err(boba_manifest::Error::from)?;
        if doc.contains_key("package") {
            manifests.insert(
                SourceId::path(".")?,
                (dir.to_path_buf(), Manifest::from_str(&input)?),
            );
        } else if doc.keys().any(|key| key != "workspace" && key != "cache") {
            return Err(Error::RegistryConfig(
                "virtual workspace manifests may only declare [workspace] and [cache]".into(),
            ));
        }
        let boundary = dir.canonicalize().map_err(|source| Error::Io {
            action: "open workspace",
            path: dir.into(),
            source,
        })?;
        let mut seen = BTreeSet::new();
        for member in workspace.members {
            let source_id = SourceId::path(&member)?;
            let path = dir.join(&member).join("boba.toml");
            let canonical = path.canonicalize().map_err(|source| Error::Io {
                action: "open workspace member",
                path: path.clone(),
                source,
            })?;
            if !canonical.starts_with(&boundary) || member == "." || !seen.insert(canonical.clone())
            {
                return Err(Error::RegistryConfig(format!(
                    "invalid or duplicate workspace member {member:?}"
                )));
            }
            let manifest = Manifest::from_path(&canonical)?;
            if manifest.workspace.is_some() {
                return Err(Error::RegistryConfig(format!(
                    "nested workspace member {member:?}"
                )));
            }
            manifests.insert(source_id, (project_dir(&canonical).to_path_buf(), manifest));
        }
        if manifests.is_empty() {
            return Err(Error::RegistryConfig("workspace has no packages".into()));
        }
    } else {
        manifests.insert(
            SourceId::path(".")?,
            (dir.to_path_buf(), Manifest::from_str(&input)?),
        );
    }
    let mut definitions = BTreeMap::new();
    let mut adapters = Registries::new();
    let mut roots = Vec::new();
    for (source, (dir, manifest)) in manifests {
        let aliases = registries(
            &manifest,
            &dir,
            paths,
            offline,
            &mut definitions,
            &mut adapters,
        )?;
        let dependencies = manifest
            .dependencies()
            .into_iter()
            .map(|mut dep| {
                if let Some(canonical) = aliases.get(&dep.source) {
                    dep.source = canonical.clone();
                }
                dep
            })
            .collect();
        roots.push(ResolveRoot {
            package: PackageId {
                name: manifest.package.name,
                version: manifest.package.version,
                source,
            },
            dependencies,
            targets: manifest.package.targets,
        });
    }
    let default = SourceId::default_registry();
    if let Some(paths) = paths {
        if !adapters.contains_key(&default) {
            adapters.insert(
                default.clone(),
                Box::new(SparseHttpRegistry::open(
                    boba_core::DEFAULT_REGISTRY_URL,
                    default,
                    &paths.root.join("registry"),
                    offline,
                )?),
            );
        }
    }
    Ok(Project {
        registries: adapters,
        roots,
        cache: cache_config(&doc)?,
    })
}

pub(super) fn cache_config(doc: &toml::Table) -> Result<Option<boba_manifest::Cache>, Error> {
    doc.get("cache")
        .cloned()
        .map(toml::Value::try_into)
        .transpose()
        .map_err(|err| boba_manifest::Error::from(err).into())
}

fn registries(
    manifest: &Manifest,
    dir: &Path,
    paths: Option<&CachePaths>,
    offline: bool,
    definitions: &mut BTreeMap<SourceId, (OsString, Vec<String>)>,
    registries: &mut Registries,
) -> Result<BTreeMap<SourceId, SourceId>, Error> {
    let mut aliases = BTreeMap::new();
    for (alias, source) in &manifest.registries {
        let SourceId::Registry {
            protocol: RegistryProtocol::Boba,
            url,
        } = source
        else {
            continue;
        };
        let explicit_index = manifest.registry_indexes.get(alias);
        let index = explicit_index.map_or(url.as_str(), String::as_str);
        let mut keys = manifest
            .registry_keys
            .get(alias)
            .cloned()
            .unwrap_or_default();
        keys.sort();
        keys.dedup();
        if alias == "default" {
            continue;
        }
        let (identity, location, adapter): (SourceId, OsString, Box<dyn boba_registry::Registry>) =
            if index.starts_with("http://") || index.starts_with("https://") {
                let Some(paths) = paths else {
                    return Err(Error::MissingCache);
                };
                (
                    source.clone(),
                    index.into(),
                    Box::new(SparseHttpRegistry::open_pinned(
                        index,
                        source.clone(),
                        &paths.root.join("registry"),
                        offline,
                        &keys,
                    )?),
                )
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
                let root = root.canonicalize().map_err(boba_registry::Error::from)?;
                let local = LocalRegistry::open_pinned(&root, &keys)?;
                if explicit_index.is_some() && local.source() != source {
                    return Err(Error::RegistryConfig(format!(
                        "index {index:?} identifies as {}, expected {source}",
                        local.source()
                    )));
                }
                (
                    local.source().clone(),
                    root.into_os_string(),
                    Box::new(local),
                )
            };
        if identity != *source {
            aliases.insert(source.clone(), identity.clone());
        }
        let definition = (location, keys);
        if let Some(previous) = definitions.get(&identity) {
            if previous != &definition {
                return Err(Error::RegistryConfig(format!(
                    "conflicting index locations or trusted keys for {identity}"
                )));
            }
        } else {
            definitions.insert(identity.clone(), definition);
            registries.insert(identity, adapter);
        }
    }
    Ok(aliases)
}
