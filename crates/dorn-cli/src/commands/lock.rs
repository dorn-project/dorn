use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs,
    io::{self, Write},
    path::Path,
    rc::Rc,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

#[cfg(test)]
use dorn_abi::AbiProfile;
use dorn_cache::{BinaryCache, LocalBinaryCache};
use dorn_cas::LocalCas;
use dorn_core::{PackageId, RegistryProtocol, SourceId, Target};
use dorn_lockfile::Lockfile;
use dorn_manifest::{Manifest, Workspace};
use dorn_planner::{GreedyPlanner, JointPlanner, PlanRequest};
use dorn_registry::{
    GitRegistry, GitRegistryConfig, GitSnapshot, LocalRegistry, SparseHttpRegistry,
};
use dorn_resolver::{
    BuildVariant, ExactSolver, PubGrubSolver, Registries, ResolveRequest, ResolveRoot, Solver,
    VersionPolicy,
};

use crate::{Error, paths::CachePaths};

use super::build::{UnitCompileCost, build_backend, build_config, toolchain};

const SOLVE_BUDGET: Duration = Duration::from_secs(5);

struct Fallback {
    lock: Lockfile,
    resolvo: bool,
}

pub(crate) fn run(
    manifest_path: &Path,
    locked: bool,
    paths: Option<&CachePaths>,
    offline: bool,
    target: &Target,
    verbose: bool,
) -> Result<(), Error> {
    match lock_with(manifest_path, locked, paths, offline, target, verbose, true) {
        // A pinned Git registry snapshot may predate new dependencies; retry from the signed head.
        Err(Error::Resolver(_))
            if !locked
                && !offline
                && super::fetch::read_lock(manifest_path)
                    .is_ok_and(|lock| !lock.registries.is_empty()) =>
        {
            lock_with(
                manifest_path,
                locked,
                paths,
                offline,
                target,
                verbose,
                false,
            )
        }
        result => result,
    }
}

fn lock_with(
    manifest_path: &Path,
    locked: bool,
    paths: Option<&CachePaths>,
    offline: bool,
    target: &Target,
    verbose: bool,
    replay: bool,
) -> Result<(), Error> {
    let dir = project_dir(manifest_path);
    let lock_path = dir.join("dorn.lock");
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
    let floors = old_lock
        .as_ref()
        .map(|lock| lock.registries.clone())
        .unwrap_or_default();
    let profile = std::env::var_os("DORN_BENCH_PROFILE").is_some();
    let started = Instant::now();
    let pins = match (&old_lock, replay) {
        (Some(lock), true) => git_pins(lock),
        _ => BTreeMap::new(),
    };
    let Project {
        registries,
        roots,
        git,
        ..
    } = load_project(manifest_path, paths, offline, true, &pins)?;
    // An unusable registry is reported by resolution only if a dependency needs it, but a
    // locked snapshot that fails to replay must not fall back to an unfloored relock.
    let pins = git
        .iter()
        .filter_map(|(source, registry)| match registry.snapshot() {
            Ok(snapshot) => Some(Ok((source.clone(), snapshot))),
            Err(error) if pins.contains_key(source) => Some(Err(error)),
            Err(_) => None,
        })
        .collect::<Result<BTreeMap<_, _>, _>>()?;
    let foreign = registries.keys().any(|source| {
        matches!(
            source,
            SourceId::Registry {
                protocol: RegistryProtocol::Conan | RegistryProtocol::Vcpkg,
                ..
            }
        )
    });
    // Only pinned foreign archives need lock-time roots, so other locks work with a read-only cache.
    let rooted = paths.filter(|_| foreign);
    // Held until the roots are registered, so GC can't remove a pinned archive in between.
    let cas = rooted.map(|paths| LocalCas::open(&paths.cas)).transpose()?;
    let _gc = cas.as_ref().map(|cas| cas.lock(false)).transpose()?;
    if profile {
        eprintln!("project inputs {:.6}s", started.elapsed().as_secs_f64());
    }
    let policy = if old_lock.is_some() {
        VersionPolicy::PreferLocked
    } else {
        VersionPolicy::Newest
    };
    let request = ResolveRequest {
        roots,
        locked: old_lock,
        policy,
    };
    let phase = Instant::now();
    let seed = match crate::joint_search::fallback_seed(&request, &registries) {
        Ok(seed) => Some(seed),
        Err(error) => {
            if profile {
                eprintln!("Resolvo fallback unavailable: {error}");
            }
            None
        }
    };
    let has_seed = seed.is_some();
    let lock = if let Some(seed) = seed {
        seed
    } else {
        let baseline = PubGrubSolver.solve(&request, &registries)?;
        if let Some(paths) =
            paths.filter(|_| request.locked.is_none() && baseline.targets.contains(target))
        {
            match prefer_cached_lock(&request, &registries, &baseline, paths, target) {
                Ok(Some(cached)) => cached,
                Ok(None) => baseline,
                Err(error) => {
                    if verbose {
                        eprintln!("dorn lock: cache-aware baseline unavailable; {error}");
                    }
                    baseline
                }
            }
        } else {
            baseline
        }
    };
    if profile {
        eprintln!("baseline {:.6}s", phase.elapsed().as_secs_f64());
    }
    let lock = if request.locked.is_some() {
        println!("solver: pubgrub fallback (preserving prior lock selections)");
        lock
    } else {
        optimize_or_fallback(
            manifest_path,
            paths,
            offline,
            &pins,
            request,
            Fallback {
                lock,
                resolvo: has_seed,
            },
            verbose,
            started,
        )
    };
    let mut lock = lock;
    pin_foreign_archives(&mut lock, &registries)?;
    pin_git_releases(&mut lock, &git)?;
    no_registry_rollback(&floors, &lock)?;
    let updated = lock.to_string()?;
    if previous.as_deref() == Some(&updated) {
        return register_roots(rooted, manifest_path, &lock);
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
    register_roots(rooted, manifest_path, &lock)
}

/// Roots the lock's sources so `cache gc` keeps the foreign archives pinned for it.
fn register_roots(
    paths: Option<&CachePaths>,
    manifest: &Path,
    lock: &Lockfile,
) -> Result<(), Error> {
    paths.map_or(Ok(()), |paths| {
        super::cache::register(paths, manifest, lock)
    })
}

#[derive(Default)]
struct OptimizationProgress {
    decision: Option<String>,
    checkpoint: Option<Lockfile>,
}

#[allow(clippy::too_many_arguments)]
fn optimize_or_fallback(
    manifest_path: &Path,
    paths: Option<&CachePaths>,
    offline: bool,
    pins: &BTreeMap<SourceId, GitSnapshot>,
    request: ResolveRequest,
    baseline: Fallback,
    verbose: bool,
    started: Instant,
) -> Lockfile {
    let budget = SOLVE_BUDGET;
    let progress = Arc::new(Mutex::new(OptimizationProgress::default()));
    let result = if started.elapsed() >= budget {
        Err("optimization safety deadline exceeded".into())
    } else {
        let loading = Instant::now();
        let manifest = manifest_path.to_path_buf();
        let paths = paths.cloned();
        let pins = pins.clone();
        let report = Arc::clone(&progress);
        let fallback = Fallback {
            lock: baseline.lock.clone(),
            resolvo: baseline.resolvo,
        };
        let (tx, rx) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let result = (|| {
                let project = load_project(&manifest, paths.as_ref(), offline, true, &pins)?;
                if std::env::var_os("DORN_BENCH_PROFILE").is_some() {
                    eprintln!(
                        "optimizer project inputs {:.6}s",
                        loading.elapsed().as_secs_f64()
                    );
                }
                optimize(
                    &request,
                    &project.registries,
                    paths.as_ref(),
                    &fallback,
                    started,
                    &report,
                )
            })()
            .map_err(|err| err.to_string());
            let _ = tx.send(result);
        });
        match rx.recv_timeout(budget.saturating_sub(started.elapsed())) {
            Ok(result) if started.elapsed() < budget => result,
            Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {
                Err("optimization safety deadline exceeded".into())
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err("optimization worker stopped".into()),
        }
    };
    match result {
        Ok((lock, mode, reason)) => {
            println!("solver: {mode} ({reason})");
            if verbose {
                eprintln!("dorn lock: solver {mode}; {reason}");
            }
            lock
        }
        Err(reason) => {
            let (selected, checkpoint) = progress
                .lock()
                .map(|mut progress| (progress.decision.take(), progress.checkpoint.take()))
                .unwrap_or_default();
            let reason = if let Some(choice) = selected {
                format!("{reason}; {choice}")
            } else {
                reason
            };
            if let Some(lock) = checkpoint {
                println!("solver: hybrid (retained blocker incumbent; {reason})");
                return lock;
            }
            let mode = if baseline.resolvo {
                "resolvo"
            } else {
                "pubgrub"
            };
            println!("solver: {mode} fallback ({reason})");
            if verbose {
                eprintln!("dorn lock: using baseline lock; {reason}");
            }
            baseline.lock
        }
    }
}

fn optimize(
    request: &ResolveRequest,
    registries: &Registries,
    paths: Option<&CachePaths>,
    baseline: &Fallback,
    started: Instant,
    report: &Mutex<OptimizationProgress>,
) -> Result<(Lockfile, &'static str, String), Box<dyn std::error::Error>> {
    let fallback = &baseline.lock;
    let targets: BTreeMap<_, _> = request
        .roots
        .iter()
        .flat_map(|root| root.targets.iter())
        .map(|target| (target.to_string(), target))
        .collect();
    let versions = if let Some(paths) = paths {
        let cas = LocalCas::open(&paths.cas)?;
        let _guard = cas.lock(false)?;
        LocalBinaryCache {
            root: paths.binary_cache.clone(),
            cas: &cas,
        }
        .cached_versions()?
    } else {
        BTreeMap::new()
    };
    let variants = |_: &Target, id: &PackageId| {
        vec![BuildVariant {
            options: BTreeMap::new(),
            compile_cost: u32::from(
                !versions
                    .get(&id.key())
                    .is_some_and(|vs| vs.contains(&id.version)),
            ),
            cached_abis: Vec::new(),
        }]
    };
    let exact = ExactSolver {
        abis: &[],
        variants: &variants,
    };
    let prepared = exact.prepare(request, registries)?;
    let (use_exact, reason) =
        crate::joint_search::auto_choice(&prepared.features, SOLVE_BUDGET.as_secs());
    if let Ok(mut choice) = report.lock() {
        let selected = if use_exact { "exact" } else { "hybrid" };
        choice.decision = Some(format!("selected {selected}: {reason}"));
    }
    let validate = |lock: &Lockfile, mode: &str| -> Result<(), Box<dyn std::error::Error>> {
        let validation = Instant::now();
        for target in targets.values() {
            GreedyPlanner.validate_build_order(lock, target)?;
            if versions.is_empty() && source_count(lock, target)? > source_count(fallback, target)?
            {
                return Err(
                    format!("{mode} candidate increased compile-miss cost for {target}").into(),
                );
            }
        }
        if lock != fallback || !baseline.resolvo {
            let prior: BTreeSet<_> = fallback
                .packages
                .iter()
                .map(|p| (&p.source, &p.name, &p.version))
                .collect();
            for target in targets.values() {
                validate_backends(lock, registries, target, |p| {
                    baseline.resolvo && prior.contains(&(&p.source, &p.name, &p.version))
                })?;
            }
        }
        if let Some(paths) = paths.filter(|_| !versions.is_empty() && lock != fallback) {
            let cas = LocalCas::open(&paths.cas)?;
            let _guard = cas.lock(false)?;
            let cache = LocalBinaryCache {
                root: paths.binary_cache.clone(),
                cas: &cas,
            };
            for target in targets.values() {
                if same_target_plan(lock, fallback, target)? {
                    continue;
                }
                if increases_plan_cost(
                    &plan_request(&pinned(lock, registries)?, registries, target)?,
                    &plan_request(&pinned(fallback, registries)?, registries, target)?,
                    &cache,
                )? {
                    return Err(format!(
                        "{mode} candidate increased cache-aware plan cost for {target}"
                    )
                    .into());
                }
            }
        }
        if std::env::var_os("DORN_BENCH_PROFILE").is_some() {
            eprintln!(
                "optimizer validation {:.6}s",
                validation.elapsed().as_secs_f64()
            );
        }
        Ok(())
    };
    let (lock, mode) = if use_exact {
        let (lock, _) = exact.solve_prepared(prepared)?;
        (lock, "exact")
    } else {
        let [root] = request.roots.as_slice() else {
            return Err("hybrid requires one root".into());
        };
        let [target] = root.targets.as_slice() else {
            return Err("hybrid requires one target".into());
        };
        let budget = crate::joint_search::Budget {
            started,
            seconds: SOLVE_BUDGET.as_secs(),
        };
        let variants_for = |id: &PackageId| variants(target, id);
        if baseline.resolvo {
            let result = crate::joint_search::auto_hybrid(
                request,
                registries,
                &variants_for,
                None,
                budget,
                (fallback.clone(), prepared),
                |lock, _| {
                    validate(lock, "hybrid")?;
                    if started.elapsed() < SOLVE_BUDGET {
                        if let Ok(mut progress) = report.lock() {
                            progress.checkpoint = Some(lock.clone());
                        }
                    }
                    Ok(())
                },
            )?;
            (result.lock, if result.proven { "exact" } else { "hybrid" })
        } else {
            let (lock, _) = crate::joint_search::hybrid(
                request,
                registries,
                &variants_for,
                None,
                budget,
                None,
            )?;
            (lock, "hybrid")
        }
    };
    validate(&lock, mode)?;
    Ok((lock, mode, reason))
}

fn source_count(lock: &Lockfile, target: &Target) -> Result<usize, dorn_lockfile::Error> {
    Ok(lock
        .graph_for(target)?
        .packages
        .into_iter()
        .filter(|p| !lock.roots.iter().any(|root| root.source == p.source))
        .count())
}

fn same_target_plan(
    candidate: &Lockfile,
    baseline: &Lockfile,
    target: &Target,
) -> Result<bool, dorn_lockfile::Error> {
    let candidate_graph = candidate.graph_for(target)?;
    let baseline_graph = baseline.graph_for(target)?;
    let is_root =
        |lock: &Lockfile, source: &SourceId| lock.roots.iter().any(|root| root.source == *source);
    let active_features = |package: &dorn_lockfile::LockedPackage| {
        package
            .features
            .iter()
            .filter(|(_, targets)| targets.contains(target))
            .map(|(feature, _)| feature.clone())
            .collect::<Vec<_>>()
    };
    Ok(candidate_graph.edges == baseline_graph.edges
        && candidate_graph.packages.len() == baseline_graph.packages.len()
        && candidate_graph
            .packages
            .iter()
            .zip(baseline_graph.packages)
            .all(|(a, b)| {
                a.name == b.name
                    && a.version == b.version
                    && a.source == b.source
                    && a.checksum == b.checksum
                    && is_root(candidate, &a.source) == is_root(baseline, &b.source)
                    && active_features(a) == active_features(b)
            }))
}

fn increases_plan_cost(
    candidate: &PlanRequest<'_>,
    baseline: &PlanRequest<'_>,
    cache: &dyn BinaryCache,
) -> Result<bool, Box<dorn_planner::Error>> {
    let candidate = JointPlanner
        .cost(candidate, cache, &UnitCompileCost)
        .map_err(Box::new)?;
    let baseline = JointPlanner
        .cost(baseline, cache, &UnitCompileCost)
        .map_err(Box::new)?;
    Ok(candidate.objective() > baseline.objective())
}

fn prefer_cached_lock(
    request: &ResolveRequest,
    registries: &Registries,
    baseline: &Lockfile,
    paths: &CachePaths,
    target: &Target,
) -> Result<Option<Lockfile>, Error> {
    let cas = LocalCas::open(&paths.cas)?;
    let _lock = cas.lock(false)?;
    let cache = LocalBinaryCache {
        root: paths.binary_cache.clone(),
        cas: &cas,
    };
    let versions = cache
        .cached_versions()
        .map_err(dorn_planner::Error::from)
        .map_err(Box::new)?;
    if versions.is_empty() {
        return Ok(None);
    }
    let mut request = request.clone();
    request.policy = VersionPolicy::PreferVersions(versions);
    let cached = PubGrubSolver.solve(&request, registries)?;
    if &cached == baseline {
        return Ok(None);
    }
    let baseline = &pinned(baseline, registries)?;
    let cached = pinned(&cached, registries)?;
    let candidates = [baseline, &cached]
        .into_iter()
        .map(|lock| plan_request(lock, registries, target))
        .collect::<Result<Vec<_>, Error>>()?;
    let best = JointPlanner
        .choose(candidates, &cache, &UnitCompileCost)
        .map_err(Box::new)?;
    if best != Some(&cached) {
        return Ok(None);
    }
    for target in &cached.targets {
        GreedyPlanner
            .validate_build_order(&cached, target)
            .map_err(Box::new)?;
        validate_backends(&cached, registries, target, |_| false)?;
    }
    Ok(Some(cached))
}

fn validate_backends(
    lock: &Lockfile,
    registries: &Registries,
    target: &Target,
    skip: impl Fn(&dorn_lockfile::LockedPackage) -> bool,
) -> Result<(), Error> {
    for package in lock.graph_for(target)?.packages {
        if lock.roots.iter().any(|root| root.source == package.source) || skip(package) {
            continue;
        }
        let id = PackageId {
            source: package.source.clone(),
            name: package.name.clone(),
            version: package.version.clone(),
        };
        let registry = registries
            .get(&id.source)
            .ok_or_else(|| dorn_resolver::Error::MissingRegistry(id.source.clone()))?;
        build_backend(&id, &registry.package(&id)?.build.backend, target)?;
    }
    Ok(())
}

fn plan_request<'a>(
    lock: &'a Lockfile,
    registries: &Registries,
    target: &Target,
) -> Result<PlanRequest<'a>, Error> {
    let env = dorn_toolchain::ProbeEnv::from_process();
    let toolchain = toolchain(&env, target)?;
    let (_, msvc_toolset) = dorn_toolchain::msvc_build_env_with_identity(env, &toolchain)?;
    let abi = toolchain.abi_profile("release", None)?;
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
            .ok_or_else(|| dorn_resolver::Error::MissingRegistry(package.source.clone()))?;
        let summary = registry.package(&package)?;
        if Some(summary.checksum) != locked.checksum {
            return Err(dorn_registry::Error::Checksum {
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
}

pub(super) fn project_dir(manifest_path: &Path) -> &Path {
    manifest_path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

pub(crate) fn workspace_manifest(manifest: &Path) -> std::path::PathBuf {
    if manifest.file_name().is_none_or(|name| name != "dorn.toml") {
        return manifest.into();
    }
    let Ok(canonical) = manifest.canonicalize() else {
        return manifest.into();
    };
    for dir in project_dir(&canonical).ancestors().skip(1) {
        let candidate = dir.join("dorn.toml");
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
                    .join("dorn.toml")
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
    /// Git registry v1 adapters, also present in `registries`.
    pub git: BTreeMap<SourceId, Rc<GitRegistry>>,
    pub cache: Option<dorn_manifest::Cache>,
    roots: Vec<ResolveRoot>,
}

pub(super) fn load_project(
    manifest_path: &Path,
    paths: Option<&CachePaths>,
    offline: bool,
    memoize_indexes: bool,
    pins: &BTreeMap<SourceId, GitSnapshot>,
) -> Result<Project, Error> {
    let read = |path: &Path| {
        fs::read_to_string(path).map_err(|source| Error::Io {
            action: "read",
            path: path.into(),
            source,
        })
    };
    let input = read(manifest_path)?;
    let doc: toml::Table = toml::from_str(&input).map_err(dorn_manifest::Error::from)?;
    let dir = project_dir(manifest_path);
    let mut manifests = BTreeMap::new();
    if let Some(workspace) = doc.get("workspace") {
        let workspace: Workspace = workspace
            .clone()
            .try_into()
            .map_err(dorn_manifest::Error::from)?;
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
            let path = dir.join(&member).join("dorn.toml");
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
    let mut git = BTreeMap::new();
    let mut roots = Vec::new();
    for (source, (dir, manifest)) in manifests {
        let aliases = registries(
            &manifest,
            &dir,
            paths,
            offline,
            memoize_indexes,
            pins,
            &mut definitions,
            &mut adapters,
            &mut git,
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
        if let std::collections::btree_map::Entry::Vacant(entry) = adapters.entry(default) {
            let adapter = SparseHttpRegistry::open(
                dorn_core::DEFAULT_REGISTRY_URL,
                entry.key().clone(),
                &paths.root.join("registry"),
                offline,
            )?;
            entry.insert(Box::new(if memoize_indexes {
                adapter.memoize_indexes()
            } else {
                adapter
            }));
        }
    }
    Ok(Project {
        registries: adapters,
        git,
        roots,
        cache: cache_config(&doc)?,
    })
}

fn pinned(lock: &Lockfile, registries: &Registries) -> Result<Lockfile, Error> {
    let mut lock = lock.clone();
    pin_foreign_archives(&mut lock, registries)?;
    Ok(lock)
}

/// A relock never moves a Git registry below the old lock's signed sequence, nor to a
/// different manifest at that sequence.
fn no_registry_rollback(
    floors: &[dorn_lockfile::LockedRegistry],
    new: &Lockfile,
) -> Result<(), Error> {
    for registry in &new.registries {
        if let Some(locked) = floors.iter().find(|locked| {
            locked.source == registry.source
                && (locked.sequence > registry.sequence
                    || locked.sequence == registry.sequence && locked.manifest != registry.manifest)
        }) {
            return Err(dorn_registry::Error::Signature(format!(
                "{} head sequence {} conflicts with locked sequence {}; delete dorn.lock to rebootstrap",
                registry.source, registry.sequence, locked.sequence
            ))
            .into());
        }
    }
    Ok(())
}

/// Snapshots recorded by a lock, replayed instead of the current head.
pub(super) fn git_pins(lock: &Lockfile) -> BTreeMap<SourceId, GitSnapshot> {
    lock.registries
        .iter()
        .map(|registry| {
            (
                registry.source.clone(),
                GitSnapshot {
                    revision: registry.revision.clone(),
                    sequence: registry.sequence,
                    manifest: registry.manifest,
                },
            )
        })
        .collect()
}

/// Records each used Git registry snapshot plus the selected releases' SHA-512 pins and
/// provenance. Metadata only: no archive is downloaded at lock time.
fn pin_git_releases(
    lock: &mut Lockfile,
    git: &BTreeMap<SourceId, Rc<GitRegistry>>,
) -> Result<(), Error> {
    let mut used = BTreeMap::new();
    for locked in &mut lock.packages {
        let Some(registry) = git.get(&locked.source) else {
            continue;
        };
        let release = registry.release(&PackageId {
            name: locked.name.clone(),
            version: locked.version.clone(),
            source: locked.source.clone(),
        })?;
        locked.sha512 = release.source.sha512;
        let provenance = release.provenance;
        locked.provenance = Some(dorn_lockfile::LockedProvenance {
            ecosystem: provenance.ecosystem,
            status: format!("{:?}", provenance.status).to_lowercase(),
            license: Some(release.metadata.license),
            upstream_url: provenance.upstream_url,
            upstream_ref: provenance.upstream_ref,
            upstream_revision: provenance.upstream_revision,
            importer_version: provenance.importer_version.map(|v| v.to_string()),
        });
        used.insert(locked.source.clone(), registry.snapshot()?);
    }
    lock.registries = used
        .into_iter()
        .map(|(source, snapshot)| dorn_lockfile::LockedRegistry {
            source,
            format: dorn_lockfile::REGISTRY_FORMAT,
            revision: snapshot.revision,
            sequence: snapshot.sequence,
            manifest: snapshot.manifest,
        })
        .collect();
    Ok(())
}

/// Conan/vcpkg listings carry stand-in checksums; download and verify only the selected
/// archives and record their BLAKE3 digests.
fn pin_foreign_archives(lock: &mut Lockfile, registries: &Registries) -> Result<(), Error> {
    for locked in &mut lock.packages {
        if !matches!(
            locked.source,
            SourceId::Registry {
                protocol: RegistryProtocol::Conan | RegistryProtocol::Vcpkg,
                ..
            }
        ) {
            continue;
        }
        let id = PackageId {
            name: locked.name.clone(),
            version: locked.version.clone(),
            source: locked.source.clone(),
        };
        let registry = registries
            .get(&id.source)
            .ok_or_else(|| dorn_resolver::Error::MissingRegistry(id.source.clone()))?;
        // The solver recorded the listing's checksum; `package` reuses that listing's metadata.
        let listed = registry
            .versions(&id.name)?
            .into_iter()
            .find(|summary| summary.id == id)
            .map(|summary| summary.checksum);
        let summary = registry.package(&id)?;
        if locked.checksum != listed && locked.checksum != Some(summary.checksum) {
            return Err(dorn_registry::Error::Checksum {
                expected: locked
                    .checksum
                    .ok_or_else(|| Error::MissingSourceChecksum(id.clone()))?,
                actual: summary.checksum,
            }
            .into());
        }
        locked.checksum = Some(summary.checksum);
        locked.sha256 = summary.sha256;
        locked.download_url = summary.download_url;
    }
    Ok(())
}

pub(super) fn cache_config(doc: &toml::Table) -> Result<Option<dorn_manifest::Cache>, Error> {
    doc.get("cache")
        .cloned()
        .map(toml::Value::try_into)
        .transpose()
        .map_err(|err| dorn_manifest::Error::from(err).into())
}

#[allow(clippy::too_many_arguments)]
fn registries(
    manifest: &Manifest,
    dir: &Path,
    paths: Option<&CachePaths>,
    offline: bool,
    memoize_indexes: bool,
    pins: &BTreeMap<SourceId, GitSnapshot>,
    definitions: &mut BTreeMap<SourceId, (OsString, Vec<String>)>,
    registries: &mut Registries,
    git: &mut BTreeMap<SourceId, Rc<GitRegistry>>,
) -> Result<BTreeMap<SourceId, SourceId>, Error> {
    let mut aliases = BTreeMap::new();
    for (alias, source) in &manifest.registries {
        let url = match source {
            SourceId::Registry {
                protocol: RegistryProtocol::Dorn,
                url,
            } => url,
            SourceId::Registry {
                protocol: protocol @ (RegistryProtocol::Conan | RegistryProtocol::Vcpkg),
                url,
            } => {
                let Some(paths) = paths else {
                    return Err(Error::MissingCache);
                };
                let index = manifest
                    .registry_indexes
                    .get(alias)
                    .map_or(url.as_str(), String::as_str);
                // Canonical paths, so workspace members naming one directory differently agree.
                let canonical = |path: &str| {
                    dir.join(path)
                        .canonicalize()
                        .map_err(dorn_registry::Error::from)
                };
                let location = if index.contains("://") {
                    index.to_owned()
                } else {
                    canonical(index)?.to_string_lossy().into_owned()
                };
                let overlay = manifest
                    .registry_overlays
                    .get(alias)
                    .map(|overlay| canonical(overlay))
                    .transpose()?;
                let reviewed = overlay.as_ref().map(LocalRegistry::open).transpose()?;
                let adapter: Box<dyn dorn_registry::ForeignIndex> =
                    if *protocol == RegistryProtocol::Conan {
                        Box::new(dorn_migrate::ConanCenter)
                    } else {
                        Box::new(dorn_migrate::VcpkgFilesystem)
                    };
                let foreign = dorn_registry::ForeignRegistry::open(
                    source.clone(),
                    &location,
                    &paths.root.join("registry"),
                    offline,
                    reviewed,
                    adapter,
                )?;
                let definition = (
                    OsString::from(location),
                    overlay
                        .map(|overlay| overlay.to_string_lossy().into_owned())
                        .into_iter()
                        .collect(),
                );
                match definitions.get(source) {
                    Some(previous) if *previous != definition => {
                        return Err(Error::RegistryConfig(format!(
                            "conflicting index locations or overlays for {source}"
                        )));
                    }
                    Some(_) => {}
                    None => {
                        definitions.insert(source.clone(), definition);
                        registries.insert(source.clone(), Box::new(foreign));
                    }
                }
                continue;
            }
            _ => continue,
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
        if let Some(policy) = manifest.registry_git.get(alias) {
            let Some(paths) = paths else {
                return Err(Error::MissingCache);
            };
            let location = if index.contains("://") {
                index.to_owned()
            } else {
                // Not canonicalized: offline replay must not need the mirror to exist.
                std::path::absolute(dir.join(index))
                    .map_err(dorn_registry::Error::from)?
                    .to_string_lossy()
                    .into_owned()
            };
            let definition = (
                OsString::from(format!(
                    "{location} {} {}",
                    policy.reference, policy.minimum_sequence
                )),
                keys.clone(),
            );
            match definitions.get(source) {
                Some(previous) if *previous != definition => {
                    return Err(Error::RegistryConfig(format!(
                        "conflicting Git registry locations, refs or trusted keys for {source}"
                    )));
                }
                Some(_) => {}
                None => {
                    let adapter = Rc::new(GitRegistry::open(
                        source.clone(),
                        GitRegistryConfig {
                            identity: url.clone(),
                            location,
                            reference: policy.reference.clone(),
                            trusted_keys: keys,
                            minimum_sequence: policy.minimum_sequence,
                        },
                        &paths.root.join("registry"),
                        offline,
                        pins.get(source).cloned(),
                    )?);
                    definitions.insert(source.clone(), definition);
                    registries.insert(source.clone(), Box::new(Rc::clone(&adapter)));
                    git.insert(source.clone(), adapter);
                }
            }
            continue;
        }
        if alias == "default" {
            continue;
        }
        let (identity, location, adapter): (SourceId, OsString, Box<dyn dorn_registry::Registry>) =
            if index.starts_with("http://") || index.starts_with("https://") {
                let Some(paths) = paths else {
                    return Err(Error::MissingCache);
                };
                let adapter = SparseHttpRegistry::open_pinned(
                    index,
                    source.clone(),
                    &paths.root.join("registry"),
                    offline,
                    &keys,
                )?;
                (
                    source.clone(),
                    index.into(),
                    Box::new(if memoize_indexes {
                        adapter.memoize_indexes()
                    } else {
                        adapter
                    }),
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
                let root = root.canonicalize().map_err(dorn_registry::Error::from)?;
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

#[cfg(test)]
mod tests {
    #[test]
    fn relock_rejects_registry_rollback() {
        let snapshot = |sequence| dorn_lockfile::LockedRegistry {
            source: dorn_core::SourceId::default_registry(),
            format: dorn_lockfile::REGISTRY_FORMAT,
            revision: "a".repeat(64),
            sequence,
            manifest: dorn_core::Digest::of(b"m"),
        };
        let lock = |sequence| Lockfile {
            version: dorn_lockfile::FORMAT_VERSION,
            targets: Vec::new(),
            roots: Vec::new(),
            registries: vec![snapshot(sequence)],
            packages: Vec::new(),
        };
        let floor = |sequence| [snapshot(sequence)];
        assert!(super::no_registry_rollback(&floor(9), &lock(9)).is_ok());
        assert!(super::no_registry_rollback(&floor(8), &lock(9)).is_ok());
        assert!(super::no_registry_rollback(&floor(9), &lock(8)).is_err());
        let mut conflicting = lock(9);
        conflicting.registries[0].manifest = dorn_core::Digest::of(b"other");
        assert!(super::no_registry_rollback(&floor(9), &conflicting).is_err());
    }

    use super::*;
    use crate::joint_search::auto_choice;
    use dorn_resolver::ModelFeatures;

    #[test]
    fn unchanged_target_does_not_veto_a_cache_hit_on_another_target() {
        use dorn_abi::{CRuntime, CompilerFamily, CompilerId, CxxStdlib};
        use dorn_cache::ArtifactManifest;
        use dorn_core::{Digest, Version};
        use dorn_planner::Planner;

        let first: Target = "aarch64-linux-gnu".parse().unwrap();
        let second: Target = "x86_64-linux-gnu".parse().unwrap();
        let root = SourceId::path(".").unwrap();
        let registry = SourceId::default_registry();
        let checksum = Digest::of(b"archive");
        let project = |release| {
            Lockfile::from_str(&format!(
                "version = 1\ntargets = ['{first}', '{second}']\n\
                 [[roots]]\nsource = '{root}'\ntargets = ['{first}', '{second}']\n\
                 [[package]]\nname = 'consumer'\nversion = '1.0.0'\nsource = '{root}'\n\
                 [[package.dependency]]\nname = 'a'\nversion = '{release}.0.0'\nsource = '{registry}'\ncfg = 'cfg(target_arch = \"x86_64\")'\n\
                 [[package]]\nname = 'a'\nversion = '{release}.0.0'\nsource = '{registry}'\nchecksum = '{checksum}'\n"
            ))
            .unwrap()
        };
        let baseline = project(1);
        let improved = project(2);
        assert!(same_target_plan(&improved, &baseline, &first).unwrap());
        assert!(!same_target_plan(&improved, &baseline, &second).unwrap());
        let plan = |target: &Target, lock| PlanRequest {
            lock,
            target: target.clone(),
            abi: AbiProfile {
                target: target.clone(),
                compiler: CompilerId {
                    family: CompilerFamily::Gcc,
                    version: Version::new(11, 0, 0),
                },
                cxx_stdlib: CxxStdlib::Libstdcxx,
                c_runtime: CRuntime::Glibc {
                    min: Version::new(2, 35, 0),
                },
                cxx_standard: None,
                build_profile: "release".into(),
                flags: BTreeMap::new(),
            },
            configs: BTreeMap::new(),
        };
        let tmp = tempfile::tempdir().unwrap();
        let cas = LocalCas::open(tmp.path().join("cas")).unwrap();
        let _guard = cas.lock(false).unwrap();
        let cache = LocalBinaryCache {
            root: tmp.path().join("cache"),
            cas: &cas,
        };
        let build = GreedyPlanner
            .plan(&plan(&second, &improved), &cache, &UnitCompileCost)
            .unwrap();
        cache
            .store(&build.units[0].key, &ArtifactManifest::default())
            .unwrap();
        let increases = |target, candidate, baseline| {
            increases_plan_cost(&plan(target, candidate), &plan(target, baseline), &cache).unwrap()
        };
        assert!(!increases(&second, &improved, &baseline));
        assert!(increases(&second, &baseline, &improved));
        assert!(!increases(&first, &improved, &baseline));
    }

    #[test]
    fn auto_accounts_for_component_size_not_just_total_variables() {
        let mut features = ModelFeatures {
            candidates: 32_000,
            variables: 16_000,
            edges: 120_000,
            binding_edges: 32_000,
            cost_spread: 40,
            component_variables: vec![16_000],
            path_transitions: None,
        };
        assert!(!auto_choice(&features, 5).0);
        features.path_transitions = Some(256_000);
        assert!(auto_choice(&features, 5).0);
        features.path_transitions = None;
        features.component_variables = vec![100; 160];
        assert!(auto_choice(&features, 5).0);
        assert!(auto_choice(&ModelFeatures::default(), 5).0);
    }

    #[test]
    fn auto_estimates_branching_from_binding_edges() {
        let mut features = ModelFeatures {
            candidates: 32_000,
            variables: 16_000,
            edges: 120_000,
            binding_edges: 32_000,
            cost_spread: 40,
            component_variables: vec![16_000],
            path_transitions: None,
        };
        assert!(!auto_choice(&features, 5).0);
        features.binding_edges = 0;
        assert!(auto_choice(&features, 5).0);
    }

    #[test]
    fn auto_limits_large_component_estimates_by_reduced_row_work() {
        let mut features = ModelFeatures {
            candidates: 60_000,
            variables: 30_000,
            edges: 90_000,
            binding_edges: 60_000,
            cost_spread: 40,
            component_variables: vec![30_000],
            path_transitions: None,
        };
        assert!(auto_choice(&features, 5).0);
        features.edges += 20_000;
        assert!(!auto_choice(&features, 5).0);
    }
}
