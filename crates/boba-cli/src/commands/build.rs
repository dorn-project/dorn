use std::{
    fs,
    io::{self, Write},
    num::NonZeroUsize,
    path::Path,
};

use boba_build::{
    AutotoolsBackend, BuildBackend, CMakeBackend, ExecutionContext, MesonBackend, RecipeBackend,
    execute,
};
use boba_cache::{BinaryCache, LocalBinaryCache, RemoteBinaryCache};
use boba_cas::LocalCas;
use boba_core::{PackageSummary, Target};
use boba_planner::{
    Action, BuildConfig, CostModel, GreedyPlanner, PlanRequest, PlannedUnit, Planner,
};
use boba_toolchain::{ProbeEnv, Toolchain};

use crate::{Error, paths::CachePaths};

use super::fetch::LockedProject;

#[derive(Clone, Copy)]
pub(crate) struct BuildPolicy {
    pub offline: bool,
    pub allow_unsandboxed: bool,
}

pub(crate) fn run(
    manifest_path: &Path,
    target: Target,
    profile: &str,
    paths: &CachePaths,
    policy: BuildPolicy,
    compile_commands: bool,
) -> Result<(), Error> {
    let cas = LocalCas::open(&paths.cas)?;
    let _lock = cas.lock(false)?;
    let cache = LocalBinaryCache {
        root: paths.binary_cache.clone(),
        cas: &cas,
    };
    let units = build(manifest_path, target, profile, paths, &cache, policy)?;
    if compile_commands {
        export_commands(manifest_path, paths, &units)?;
    }
    for unit in units {
        let action = match unit.action {
            Action::FetchBinary { .. } => "cached",
            Action::BuildFromSource { .. } => "built",
        };
        println!(
            "{action} {} {} {}",
            unit.package.name,
            unit.package.version,
            &unit.key.hex()[..12]
        );
    }
    Ok(())
}

fn export_commands(
    manifest: &Path,
    paths: &CachePaths,
    units: &[PlannedUnit],
) -> Result<(), Error> {
    let io_error = |action, path: &Path, source| Error::Io {
        action,
        path: path.into(),
        source,
    };
    let mut entries = Vec::new();
    for unit in units {
        let path = paths
            .build
            .join(unit.key.hex())
            .join("build/compile_commands.json");
        match fs::read(&path) {
            Ok(bytes) => entries.extend(serde_json::from_slice::<Vec<serde_json::Value>>(&bytes)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if matches!(unit.action, Action::FetchBinary { .. }) {
                    eprintln!(
                        "warning: no local compile commands for {}",
                        unit.package.name
                    );
                }
            }
            Err(error) => return Err(io_error("read", &path, error)),
        }
    }
    entries.sort_by_cached_key(|entry| {
        (
            entry["file"].as_str().unwrap_or_default().to_owned(),
            entry.to_string(),
        )
    });
    entries.dedup();
    let dir = super::lock::project_dir(manifest).join(".boba");
    fs::create_dir_all(&dir).map_err(|error| io_error("create directory", &dir, error))?;
    let database = dir.join("compile_commands.json");
    let mut temp = tempfile::NamedTempFile::new_in(&dir)
        .map_err(|error| io_error("create", &database, error))?;
    serde_json::to_writer_pretty(&mut temp, &entries)?;
    writeln!(temp).map_err(|error| io_error("write", &database, error))?;
    temp.persist(&database)
        .map_err(|error| io_error("publish", &database, error.error))?;
    let include = std::path::absolute(dir.join("prefix/include"))
        .map_err(|error| io_error("resolve", &dir, error))?;
    let flags = dir.join("compile_flags.txt");
    fs::write(&flags, format!("-I\n{}\n", include.display()))
        .map_err(|error| io_error("write", &flags, error))
}

pub(super) fn build(
    manifest_path: &Path,
    target: Target,
    profile: &str,
    paths: &CachePaths,
    cache: &LocalBinaryCache<'_>,
    policy: BuildPolicy,
) -> Result<Vec<PlannedUnit>, Error> {
    let offline = policy.offline;
    let project = LockedProject::open(manifest_path, paths, offline)?;
    let sources = project.sources(&target)?;
    super::cache::register(paths, manifest_path, &project.lock)?;
    if sources.is_empty() {
        return Ok(Vec::new());
    }
    let env = ProbeEnv::from_process();
    let toolchain = toolchain(&env, &target)?;
    let abi = toolchain.abi_profile(profile, None)?;
    let mut configs = std::collections::BTreeMap::new();
    let mut backends = std::collections::BTreeMap::<_, &dyn BuildBackend>::new();
    for (package, checksum) in &sources {
        let summary = project.registry(package)?.package(package)?;
        if summary.checksum != *checksum {
            return Err(boba_registry::Error::Checksum {
                expected: *checksum,
                actual: summary.checksum,
            }
            .into());
        }
        let backend: &dyn BuildBackend = match summary.build.backend.as_str() {
            "cmake" => &CMakeBackend,
            "meson" => &MesonBackend,
            "recipe" => &RecipeBackend,
            "autotools" => &AutotoolsBackend,
            _ => {
                return Err(Error::UnsupportedBackend {
                    package: Box::new(package.clone()),
                    backend: summary.build.backend,
                });
            }
        };
        backends.insert(package.clone(), backend);
        configs.insert(package.key(), vec![build_config(summary, &target, profile)]);
    }
    let remote = project
        .cache
        .as_ref()
        .filter(|_| !offline)
        .map(|config| RemoteBinaryCache::open(cache, &config.remote, &config.trusted_keys))
        .transpose()
        .map_err(boba_build::Error::from)
        .map_err(Box::new)?;
    let lookup: &dyn BinaryCache = remote
        .as_ref()
        .map_or(cache as &dyn BinaryCache, |remote| remote);
    let plan = GreedyPlanner
        .plan(
            &PlanRequest {
                lock: &project.lock,
                target,
                abi: abi.clone(),
                configs,
            },
            lookup,
            &UnitCompileCost,
        )
        .map_err(Box::new)?;
    for unit in &plan.units {
        if matches!(unit.action, Action::BuildFromSource { .. }) {
            project.fetch(&unit.package, &sources[&unit.package], cache.cas)?;
        }
    }
    execute(
        &plan,
        &ExecutionContext {
            cache,
            source_checksums: &sources,
            build_root: &paths.build,
            staging_root: &paths.staging,
            backends: &backends,
            toolchain: &toolchain,
            abi: &abi,
            env: &env,
            jobs: std::thread::available_parallelism().map_or(1, NonZeroUsize::get),
            allow_unsandboxed: policy.allow_unsandboxed,
        },
    )
    .map_err(Box::new)?;
    Ok(plan.units)
}

pub(super) fn toolchain(env: &ProbeEnv, target: &Target) -> Result<Toolchain, Error> {
    let (candidates, errors) = boba_toolchain::detect(env);
    candidates
        .into_iter()
        .find(|toolchain| &toolchain.target == target)
        .ok_or_else(|| Error::NoToolchain {
            target: target.clone(),
            details: errors
                .into_iter()
                .filter(|err| !matches!(err, boba_toolchain::Error::Unimplemented(_)))
                .map(|err| format!("; {err}"))
                .collect(),
        })
}

pub(super) fn build_config(summary: PackageSummary, target: &Target, profile: &str) -> BuildConfig {
    let mut options = summary.build.options;
    options.remove("boba.language");
    if let Some(language) = summary.language {
        options.insert("boba.language".into(), language);
    }
    if matches!(summary.build.backend.as_str(), "cmake" | "meson")
        && target.os == boba_core::Os::Linux
    {
        options.insert("boba.elf-rpath".into(), "origin-v1".into());
    }
    options.insert("boba.backend".into(), summary.build.backend);
    BuildConfig {
        profile: profile.into(),
        options,
    }
}

pub(super) struct UnitCompileCost;

impl CostModel for UnitCompileCost {
    fn compile_cost(&self, _: &PlannedUnit) -> u64 {
        1
    }
}
