use std::{collections::BTreeMap, num::NonZeroUsize, path::Path};

use boba_build::{
    BuildBackend, CMakeBackend, ExecutionContext, MesonBackend, RecipeBackend, execute,
};
use boba_cache::LocalBinaryCache;
use boba_cas::LocalCas;
use boba_core::{Os, Target};
use boba_planner::{
    Action, BuildConfig, Cost, CostModel, GreedyPlanner, PlanRequest, PlannedUnit, Planner,
};
use boba_toolchain::{AppleSdk, ProbeEnv};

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
            _ => {
                return Err(Error::UnsupportedBackend {
                    package: Box::new(package.clone()),
                    backend: summary.build.backend,
                });
            }
        };
        backends.insert(package.clone(), backend);
        let mut options = summary.build.options;
        options.insert("boba.backend".into(), summary.build.backend);
        record_backend_options(&mut options, backend.name(), &target.os);
        record_sdk_options(&mut options, &target.os, toolchain.apple_sdk.as_ref());
        configs.insert(
            package.key(),
            vec![BuildConfig {
                profile: profile.into(),
                options,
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

fn record_sdk_options(options: &mut BTreeMap<String, String>, os: &Os, sdk: Option<&AppleSdk>) {
    options.remove("boba.apple-sdk-path");
    options.remove("boba.apple-sdk-version");
    if let (Os::Macos, Some(sdk)) = (os, sdk) {
        options.insert(
            "boba.apple-sdk-path".into(),
            sdk.path.to_string_lossy().into_owned(),
        );
        options.insert("boba.apple-sdk-version".into(), sdk.version.to_string());
    }
}

fn record_backend_options(options: &mut BTreeMap<String, String>, backend: &str, os: &Os) {
    match (os, backend) {
        (Os::Linux, "cmake" | "meson") => {
            options.insert("boba.elf-rpath".into(), "origin-v1".into());
        }
        (Os::Macos, "cmake") => {
            options.insert("boba.darwin-backend-args".into(), "2".into());
        }
        (Os::Macos, "meson") => {
            options.insert("boba.darwin-backend-args".into(), "3".into());
        }
        (Os::Macos, "recipe") => {
            options.insert("boba.darwin-backend-args".into(), "1".into());
        }
        _ => {}
    }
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

#[cfg(test)]
mod tests {
    use boba_cache::{BuildKey, BuildKeyInput};
    use boba_core::{Digest, PackageId, SourceId};

    use super::*;

    #[test]
    fn darwin_backend_revision_invalidates_old_cache_keys() {
        for backend in ["cmake", "meson", "recipe"] {
            let mut input = BuildKeyInput {
                package: PackageId {
                    name: "test".parse().unwrap(),
                    version: "1.0.0".parse().unwrap(),
                    source: SourceId::default_registry(),
                },
                source_checksum: Digest::of(b"same source"),
                abi_fingerprint: Digest::of(b"same ABI"),
                options: BTreeMap::from([("boba.backend".into(), backend.into())]),
                dependency_keys: Vec::new(),
            };
            let stale_key = BuildKey::compute(&input);
            record_backend_options(&mut input.options, backend, &Os::Macos);
            assert_ne!(BuildKey::compute(&input), stale_key);
        }
    }

    #[test]
    fn selected_sdk_path_and_version_change_keyed_options_independently() {
        let mut options = BTreeMap::new();
        let mut sdk = AppleSdk {
            path: "/SDKs/macOS.sdk".into(),
            version: "26.5.0".parse().unwrap(),
            deployment_target: "11.0.0".parse().unwrap(),
            libtool: None,
        };
        record_sdk_options(&mut options, &Os::Macos, Some(&sdk));
        let previous = options.clone();
        sdk.path = "/other/macOS.sdk".into();
        record_sdk_options(&mut options, &Os::Macos, Some(&sdk));
        assert_ne!(options, previous);
        let previous = options.clone();
        sdk.version = "26.6.0".parse().unwrap();
        record_sdk_options(&mut options, &Os::Macos, Some(&sdk));
        assert_ne!(options, previous);
        record_sdk_options(&mut options, &Os::Macos, None);
        assert!(options.is_empty());
    }
}
