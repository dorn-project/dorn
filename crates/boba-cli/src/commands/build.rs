use std::{
    collections::BTreeMap,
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
use boba_core::{Os, PackageSummary, Target};
use boba_planner::{
    Action, BuildConfig, CostModel, GreedyPlanner, PlanRequest, PlannedUnit, Planner,
};
use boba_toolchain::{AppleSdk, ProbeEnv, Toolchain};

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
        configs.insert(
            package.key(),
            vec![build_config(summary, &toolchain, profile)],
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

fn record_backend_options(
    options: &mut BTreeMap<String, String>,
    backend: &str,
    host: &Target,
    target: &Target,
) {
    match (&target.os, backend) {
        (Os::Linux, "cmake" | "meson") => {
            options.insert("boba.elf-rpath".into(), "origin-v1".into());
            if backend == "meson" && host != target {
                options.insert("boba.meson-cross-pkg-config".into(), "1".into());
            }
        }
        (Os::Macos, "cmake") => {
            let revision = if host == target { "5" } else { "5-cross" };
            options.insert("boba.darwin-backend-args".into(), revision.into());
        }
        (Os::Macos, "meson") => {
            let revision = if host == target { "9" } else { "9-cross" };
            options.insert("boba.darwin-backend-args".into(), revision.into());
        }
        (Os::Macos, "recipe") => {
            options.insert("boba.darwin-backend-args".into(), "1".into());
        }
        (Os::Macos, "autotools") => {
            options.insert("boba.darwin-backend-args".into(), "1".into());
        }
        _ => {}
    }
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

pub(super) fn build_config(
    summary: PackageSummary,
    toolchain: &Toolchain,
    profile: &str,
) -> BuildConfig {
    let mut options = summary.build.options;
    options.remove("boba.language");
    if let Some(language) = summary.language {
        options.insert("boba.language".into(), language);
    }
    record_backend_options(
        &mut options,
        &summary.build.backend,
        &Target::host(),
        &toolchain.target,
    );
    record_sdk_options(
        &mut options,
        &toolchain.target.os,
        toolchain.apple_sdk.as_ref(),
    );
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

#[cfg(test)]
mod tests {
    use boba_cache::{BuildKey, BuildKeyInput};
    use boba_core::{Digest, PackageId, SourceId};

    use super::*;

    #[test]
    fn darwin_backend_revision_invalidates_old_cache_keys() {
        for backend in ["cmake", "meson", "recipe", "autotools"] {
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
            let target = "aarch64-macos".parse().unwrap();
            record_backend_options(&mut input.options, backend, &target, &target);
            let native_key = BuildKey::compute(&input);
            assert_ne!(native_key, stale_key);
            if matches!(backend, "cmake" | "meson") {
                let other_host = "x86_64-macos".parse().unwrap();
                record_backend_options(&mut input.options, backend, &other_host, &target);
                assert_ne!(BuildKey::compute(&input), native_key);
            }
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
