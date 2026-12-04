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
use boba_core::Target;
use boba_planner::{
    Action, BuildConfig, Cost, CostModel, GreedyPlanner, PlanRequest, PlannedUnit, Planner,
};
use boba_toolchain::{ProbeEnv, Toolchain};

use crate::{Error, paths::CachePaths};

use super::fetch::LockedProject;

pub(crate) fn run(
    manifest_path: &Path,
    target: Target,
    profile: &str,
    paths: &CachePaths,
    offline: bool,
    compile_commands: bool,
) -> Result<(), Error> {
    let cas = LocalCas::open(&paths.cas)?;
    let _lock = cas.lock(false)?;
    let cache = LocalBinaryCache {
        root: paths.binary_cache.clone(),
        cas: &cas,
    };
    let units = build(manifest_path, target, profile, paths, &cache, offline)?;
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
    let toolchain =
        select_toolchain(candidates, &target, &env).ok_or_else(|| Error::NoToolchain {
            target: target.clone(),
            details: errors
                .into_iter()
                .filter(|err| !matches!(err, boba_toolchain::Error::Unimplemented(_)))
                .map(|err| format!("; {err}"))
                .collect(),
        })?;
    let abi = toolchain.abi_profile(profile, None)?;
    let (env, msvc_toolset) = boba_toolchain::msvc_build_env_with_identity(env, &toolchain)?;
    let mut configs = BTreeMap::new();
    let mut backends = BTreeMap::<_, &dyn BuildBackend>::new();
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
        record_msvc_toolset(&mut options, msvc_toolset.as_deref());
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

fn record_msvc_toolset(options: &mut BTreeMap<String, String>, identity: Option<&str>) {
    const KEY: &str = "boba.msvc-toolset";
    if let Some(identity) = identity {
        options.insert(KEY.into(), identity.into());
    } else {
        options.remove(KEY);
    }
}

fn select_toolchain(
    candidates: Vec<Toolchain>,
    target: &Target,
    env: &ProbeEnv,
) -> Option<Toolchain> {
    let msvc = target.env == boba_core::Env::Msvc;
    let requested = if msvc {
        env.vars
            .iter()
            .find(|(key, value)| key.eq_ignore_ascii_case("CC") && !value.is_empty())
            .and_then(|(_, value)| env.find_program(Path::new(value)))
            .and_then(|path| path.canonicalize().ok())
    } else {
        None
    };
    candidates
        .into_iter()
        .filter(|toolchain| toolchain.target == *target)
        .min_by_key(|toolchain| {
            let is_requested = requested
                .as_ref()
                .is_some_and(|path| toolchain.cc.canonicalize().is_ok_and(|cc| cc == *path));
            (msvc && toolchain.runtime.is_none(), !is_requested)
        })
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
    use super::*;
    use boba_abi::{CRuntime, CompilerFamily, CompilerId};
    use boba_cache::{BuildKey, BuildKeyInput};
    use boba_core::{Digest, PackageId, SourceId, Version};

    #[test]
    fn different_windows_toolsets_have_different_build_keys() {
        let key = |identity| {
            let mut options = BTreeMap::new();
            record_msvc_toolset(&mut options, identity);
            BuildKey::compute(&BuildKeyInput {
                package: PackageId {
                    name: "example".parse().unwrap(),
                    version: Version::new(1, 0, 0),
                    source: SourceId::default_registry(),
                },
                source_checksum: Digest::of(b"source"),
                abi_fingerprint: Digest::of(b"same ABI"),
                options,
                dependency_keys: Vec::new(),
            })
        };
        let baseline = key(Some("vc=14.40.0;sdk=10.0.22621.0"));
        assert_ne!(baseline, key(Some("vc=14.40.0;sdk=10.0.22622.0")));
        assert_ne!(baseline, key(Some("vc=14.41.0;sdk=10.0.22621.0")));
        assert_ne!(baseline, key(Some("vc=14.40.0;sdk=none")));
        assert_ne!(baseline, key(None));
    }

    #[test]
    fn prefers_discovered_clang_cl_when_requested_by_cc() {
        let dir = tempfile::tempdir().unwrap();
        let target: Target = "x86_64-windows-msvc".parse().unwrap();
        let candidate = |family, name| Toolchain {
            compiler: CompilerId {
                family,
                version: Version::new(20, 0, 0),
            },
            cc: dir.path().join(name),
            cxx: None,
            linker: None,
            archiver: None,
            target: target.clone(),
            runtime: Some(CRuntime::Msvcrt {
                static_link: false,
                debug: false,
            }),
            cxx_stdlib: None,
        };
        let msvc = candidate(CompilerFamily::Msvc, "cl.exe");
        let clang_cl = candidate(CompilerFamily::ClangCl, "clang-cl.exe");
        std::fs::write(&clang_cl.cc, []).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&clang_cl.cc, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut unidentified = clang_cl.clone();
        unidentified.runtime = None;
        let candidates = [unidentified, msvc.clone(), clang_cl.clone()];
        let mut env = ProbeEnv {
            path_dirs: vec![dir.path().into()],
            ..ProbeEnv::default()
        };
        assert_eq!(
            select_toolchain(candidates.to_vec(), &target, &env),
            Some(msvc)
        );
        env.vars.insert("CC".into(), "clang-cl.exe".into());
        assert_eq!(
            select_toolchain(candidates.to_vec(), &target, &env),
            Some(clang_cl)
        );
    }
}
