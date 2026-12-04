use std::{num::NonZeroUsize, path::Path};

use boba_build::{
    AutotoolsBackend, BuildBackend, CMakeBackend, ExecutionContext, MesonBackend, RecipeBackend,
    execute,
};
use boba_cache::{BinaryCache, LocalBinaryCache, RemoteBinaryCache};
use boba_cas::LocalCas;
use boba_core::Target;
use boba_planner::{
    Action, BuildConfig, Cost, CostModel, GreedyPlanner, PlanRequest, PlannedUnit, Planner,
};
use boba_toolchain::ProbeEnv;

use crate::{Error, paths::CachePaths};

use super::fetch::LockedProject;

pub(crate) fn run(
    manifest_path: &Path,
    target: Target,
    profile: &str,
    paths: &CachePaths,
    offline: bool,
) -> Result<(), Error> {
    let cas = LocalCas::open(&paths.cas)?;
    let _lock = cas.lock(false)?;
    let cache = LocalBinaryCache {
        root: paths.binary_cache.clone(),
        cas: &cas,
    };
    for unit in build(manifest_path, target, profile, paths, &cache, offline)? {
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

pub(super) fn build(
    manifest_path: &Path,
    target: Target,
    profile: &str,
    paths: &CachePaths,
    cache: &LocalBinaryCache<'_>,
    offline: bool,
) -> Result<Vec<PlannedUnit>, Error> {
    let project = LockedProject::open(manifest_path, paths, offline)?;
    let sources = project.sources(&target)?;
    super::cache::register(paths, manifest_path, &project.lock)?;
    if sources.is_empty() {
        return Ok(Vec::new());
    }
    let env = ProbeEnv::from_process();
    let (candidates, errors) = boba_toolchain::detect(&env);
    let toolchain = candidates
        .into_iter()
        .filter(|toolchain| toolchain.target == target)
        .min_by_key(|toolchain| target.env == boba_core::Env::Msvc && toolchain.runtime.is_none())
        .ok_or_else(|| Error::NoToolchain {
            target: target.clone(),
            details: errors
                .into_iter()
                .filter(|err| !matches!(err, boba_toolchain::Error::Unimplemented(_)))
                .map(|err| format!("; {err}"))
                .collect(),
        })?;
    let abi = toolchain.abi_profile(profile, None)?;
    let env = boba_toolchain::msvc_build_env(env, &toolchain)?;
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
        let mut options = summary.build.options;
        options.remove("boba.language");
        if let Some(language) = summary.language {
            options.insert("boba.language".into(), language);
        }
        options.insert("boba.backend".into(), summary.build.backend);
        if matches!(backend.name(), "cmake" | "meson") && target.os == boba_core::Os::Linux {
            options.insert("boba.elf-rpath".into(), "origin-v1".into());
        }
        configs.insert(
            package.key(),
            vec![BuildConfig {
                profile: profile.into(),
                options,
            }],
        );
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
            &NoCosts,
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
        },
    )
    .map_err(Box::new)?;
    Ok(plan.units)
}

struct NoCosts;

impl CostModel for NoCosts {
    fn estimate(&self, _: &PlannedUnit, _: bool) -> Cost {
        Cost {
            build_seconds: 0.0,
            download_bytes: 0,
        }
    }
}
