use std::{num::NonZeroUsize, path::Path};

use boba_build::{CMakeBackend, ExecutionContext, execute};
use boba_cache::LocalBinaryCache;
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
) -> Result<(), Error> {
    let cas = LocalCas::open(&paths.cas)?;
    let cache = LocalBinaryCache {
        root: paths.binary_cache.clone(),
        cas: &cas,
    };
    for unit in build(manifest_path, target, profile, paths, &cache)? {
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
) -> Result<Vec<PlannedUnit>, Error> {
    let project = LockedProject::open(manifest_path)?;
    let sources = project.sources(&target)?;
    if sources.is_empty() {
        return Ok(Vec::new());
    }
    let env = ProbeEnv::from_process();
    let (candidates, errors) = boba_toolchain::detect(&env);
    let toolchain = candidates
        .into_iter()
        .find(|toolchain| toolchain.target == target)
        .ok_or_else(|| Error::NoToolchain {
            target: target.clone(),
            details: errors
                .into_iter()
                .filter(|err| !matches!(err, boba_toolchain::Error::Unimplemented(_)))
                .map(|err| format!("; {err}"))
                .collect(),
        })?;
    let abi = toolchain.abi_profile(profile, None)?;
    let mut configs = std::collections::BTreeMap::new();
    for (package, checksum) in &sources {
        let summary = project.registry(package)?.package(package)?;
        if summary.checksum != *checksum {
            return Err(boba_registry::Error::Checksum {
                expected: *checksum,
                actual: summary.checksum,
            }
            .into());
        }
        if summary.build.backend != "cmake" {
            return Err(Error::UnsupportedBackend {
                package: Box::new(package.clone()),
                backend: summary.build.backend,
            });
        }
        configs.insert(
            package.key(),
            vec![BuildConfig {
                profile: profile.into(),
                options: summary.build.options,
            }],
        );
    }
    let plan = GreedyPlanner
        .plan(
            &PlanRequest {
                lock: &project.lock,
                target,
                abi: abi.clone(),
                configs,
            },
            cache,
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
            backend: &CMakeBackend,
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
