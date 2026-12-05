use std::{collections::BTreeMap, num::NonZeroUsize, path::Path};

use dorn_abi::CompilerFamily;
use dorn_build::{
    AutotoolsBackend, BuildBackend, CMakeBackend, ExecutionContext, MesonBackend, MsBuildBackend,
    RecipeBackend, execute, staging::SourceSidecars,
};
use dorn_cache::{BinaryCache, LocalBinaryCache, RemoteBinaryCache};
use dorn_cas::LocalCas;
use dorn_core::{Os, PackageId, PackageSummary, Target};
use dorn_planner::{
    Action, BuildConfig, CostModel, GreedyPlanner, PlanRequest, PlannedUnit, Planner,
};
use dorn_toolchain::{AppleSdk, ProbeEnv, Toolchain};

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
    let host = Target::host();
    if compile_commands && host.os == Os::Windows && target != host && target.os == Os::Windows {
        return Err(Box::new(dorn_build::Error::UnsupportedPlatform(
            "--compile-commands for Windows cross targets",
        ))
        .into());
    }
    let cas = LocalCas::open(&paths.cas)?;
    let _lock = cas.lock(false)?;
    let cache = LocalBinaryCache {
        root: paths.binary_cache.clone(),
        cas: &cas,
    };
    let units = build(
        manifest_path,
        target.clone(),
        profile,
        paths,
        &cache,
        policy,
    )?;
    if compile_commands {
        super::ide::export(manifest_path, paths, &target, profile, &units)?;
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
    let (env, msvc_toolset) = dorn_toolchain::msvc_build_env_with_identity(env, &toolchain)?;
    let mut configs = BTreeMap::new();
    let mut backends = BTreeMap::<_, &dyn BuildBackend>::new();
    let mut sidecars = BTreeMap::new();
    for (package, checksum) in &sources {
        let entry = project.lock.packages.iter().find(|locked| {
            locked.name == package.name
                && locked.version == package.version
                && locked.source == package.source
        });
        let summary = project.registry(package)?.locked(
            package,
            checksum,
            entry.and_then(|locked| locked.sha256.as_deref()),
            entry.and_then(|locked| locked.download_url.as_deref()),
        )?;
        if summary.checksum != *checksum {
            return Err(dorn_registry::Error::Checksum {
                expected: *checksum,
                actual: summary.checksum,
            }
            .into());
        }
        let mut sidecar_key = None;
        if let Some(registry) = project.git(package) {
            let release = registry.release(package)?;
            let (recipe, patches) = registry.sidecars(package)?;
            let recipe = recipe
                .map(|bytes| {
                    release
                        .verify_recipe(&package.name, &bytes)
                        .map_err(|error| {
                            Error::RegistryConfig(format!(
                                "{} {} recipe: {error}",
                                package.name, package.version
                            ))
                        })?;
                    Ok::<_, Error>(String::from_utf8(bytes).expect("verify_recipe checks UTF-8"))
                })
                .transpose()?;
            // Sidecars change the staged tree, so they are part of the build key.
            sidecar_key = Some(format!(
                "strip={};recipe={};patches={}",
                release.source.strip_components,
                release
                    .build
                    .recipe
                    .map(|digest| digest.to_string())
                    .unwrap_or_default(),
                release
                    .build
                    .patches
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(",")
            ));
            sidecars.insert(
                package.clone(),
                SourceSidecars {
                    strip_components: release.source.strip_components,
                    recipe,
                    patches,
                },
            );
        }
        let backend =
            build_backend_with_compiler(package, &summary.build.backend, &target, || {
                Some(toolchain.compiler.family)
            })?;
        backends.insert(package.clone(), backend);
        let mut config = build_config(summary, &toolchain, profile, msvc_toolset.as_deref());
        if let Some(key) = sidecar_key {
            config.options.insert("dorn.git-sidecars".into(), key);
        }
        configs.insert(package.key(), vec![config]);
    }
    let remote = project
        .cache
        .as_ref()
        .filter(|_| !offline)
        .map(|config| RemoteBinaryCache::open(cache, &config.remote, &config.trusted_keys))
        .transpose()
        .map_err(dorn_build::Error::from)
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
            let checksum = &sources[&unit.package];
            // Source builds re-check the current pin, so changed metadata never pairs with an old archive.
            let actual = project
                .registry(&unit.package)?
                .package(&unit.package)?
                .checksum;
            if actual != *checksum {
                return Err(dorn_registry::Error::Checksum {
                    expected: *checksum,
                    actual,
                }
                .into());
            }
            project.fetch(&unit.package, checksum, cache.cas)?;
        }
    }
    execute(
        &plan,
        &ExecutionContext {
            cache,
            source_checksums: &sources,
            sidecars: &sidecars,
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

fn record_msvc_toolset(options: &mut BTreeMap<String, String>, identity: Option<&str>) {
    const KEY: &str = "dorn.msvc-toolset";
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
    let msvc = target.env == dorn_core::Env::Msvc;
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

fn record_sdk_options(options: &mut BTreeMap<String, String>, os: &Os, sdk: Option<&AppleSdk>) {
    options.remove("dorn.apple-sdk-path");
    options.remove("dorn.apple-sdk-version");
    if let (Os::Macos, Some(sdk)) = (os, sdk) {
        options.insert(
            "dorn.apple-sdk-path".into(),
            sdk.path.to_string_lossy().into_owned(),
        );
        options.insert("dorn.apple-sdk-version".into(), sdk.version.to_string());
    }
}

fn record_backend_options(
    options: &mut BTreeMap<String, String>,
    backend: &str,
    host: &Target,
    target: &Target,
) {
    match (&target.os, backend) {
        (Os::Linux, "cmake" | "meson" | "recipe") => {
            options.insert("dorn.elf-rpath".into(), "origin-v1".into());
            if backend == "meson" && host != target {
                options.insert("dorn.meson-cross-pkg-config".into(), "1".into());
            }
        }
        (Os::Macos, "cmake") => {
            let revision = if host == target { "5" } else { "6-cross" };
            options.insert("dorn.darwin-backend-args".into(), revision.into());
        }
        (Os::Macos, "meson") => {
            let revision = if host == target { "9" } else { "9-cross" };
            options.insert("dorn.darwin-backend-args".into(), revision.into());
        }
        (Os::Macos, "recipe") => {
            options.insert("dorn.darwin-backend-args".into(), "1".into());
        }
        (Os::Macos, "autotools") => {
            options.insert("dorn.darwin-backend-args".into(), "1".into());
        }
        (Os::Windows, "msbuild") => {
            options.insert("dorn.msbuild-driver".into(), "6".into());
        }
        _ => {}
    }
}

pub(super) fn toolchain(env: &ProbeEnv, target: &Target) -> Result<Toolchain, Error> {
    let (candidates, errors) = dorn_toolchain::detect(env);
    select_toolchain(candidates, target, env).ok_or_else(|| Error::NoToolchain {
        target: target.clone(),
        details: errors
            .into_iter()
            .filter(|err| !matches!(err, dorn_toolchain::Error::Unimplemented(_)))
            .map(|err| format!("; {err}"))
            .collect(),
    })
}

pub(crate) fn build_backend(
    package: &PackageId,
    backend: &str,
    target: &Target,
) -> Result<&'static dyn BuildBackend, Error> {
    build_backend_with_compiler(package, backend, target, || {
        toolchain(&ProbeEnv::from_process(), target)
            .ok()
            .map(|toolchain| toolchain.compiler.family)
    })
}

fn build_backend_with_compiler(
    package: &PackageId,
    backend: &str,
    target: &Target,
    compiler: impl FnOnce() -> Option<CompilerFamily>,
) -> Result<&'static dyn BuildBackend, Error> {
    match backend {
        "cmake" => Ok(&CMakeBackend),
        "meson" => Ok(&MesonBackend),
        "recipe" => Ok(&RecipeBackend),
        "autotools" if AutotoolsBackend::supports_target(target) => Ok(&AutotoolsBackend),
        "msbuild" if cfg!(windows) && MsBuildBackend::supports_target(target) => match compiler() {
            None | Some(CompilerFamily::Msvc) => Ok(&MsBuildBackend),
            Some(CompilerFamily::ClangCl) => Err(Box::new(dorn_build::Error::UnsupportedPlatform(
                "MSBuild with clang-cl",
            ))
            .into()),
            Some(_) => Err(Box::new(dorn_build::Error::UnsupportedPlatform(
                "MSBuild with the selected compiler",
            ))
            .into()),
        },
        _ => Err(Error::UnsupportedBackend {
            package: Box::new(package.clone()),
            backend: backend.into(),
        }),
    }
}

pub(super) fn build_config(
    summary: PackageSummary,
    toolchain: &Toolchain,
    profile: &str,
    msvc_toolset: Option<&str>,
) -> BuildConfig {
    let mut options = summary.build.options;
    options.remove("dorn.language");
    if let Some(language) = summary.language {
        options.insert("dorn.language".into(), language);
    }
    record_backend_options(
        &mut options,
        &summary.build.backend,
        &Target::host(),
        &toolchain.target,
    );
    if summary.build.backend == "recipe"
        && toolchain.target.os == Os::Windows
        && matches!(
            toolchain.compiler.family,
            CompilerFamily::Msvc | CompilerFamily::ClangCl
        )
    {
        options.insert("dorn.msvc-recipe-driver".into(), "1".into());
    }
    record_sdk_options(
        &mut options,
        &toolchain.target.os,
        toolchain.apple_sdk.as_ref(),
    );
    record_msvc_toolset(&mut options, msvc_toolset);
    options.insert("dorn.backend".into(), summary.build.backend);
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
    use dorn_abi::{CRuntime, CompilerId};
    use dorn_cache::{BuildKey, BuildKeyInput};
    use dorn_core::{Digest, PackageId, SourceId, Version};

    use super::*;

    #[cfg(windows)]
    #[test]
    fn rejects_windows_cross_ide_export_before_opening_cache() {
        let host = Target::host();
        let target = if host.arch == dorn_core::Arch::Aarch64 {
            "x86_64-windows-msvc"
        } else {
            "aarch64-windows-msvc"
        }
        .parse()
        .unwrap();
        let temp = tempfile::tempdir().unwrap();
        let paths =
            CachePaths::resolve(Some(&temp.path().join("cache")), &host.os, |_| None).unwrap();
        let error = run(
            &temp.path().join("dorn.toml"),
            target,
            "release",
            &paths,
            BuildPolicy {
                offline: true,
                allow_unsandboxed: false,
            },
            true,
        )
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("--compile-commands for Windows cross targets"),
            "{error}"
        );
        assert!(!paths.root.exists());
    }

    #[test]
    fn msbuild_revision_only_marks_windows_msbuild_options() {
        for (triple, backend, expected) in [
            ("x86_64-windows-msvc", "msbuild", Some("6")),
            ("x86_64-windows-msvc", "cmake", None),
            ("x86_64-linux-gnu", "msbuild", None),
        ] {
            let target = triple.parse().unwrap();
            let mut options = BTreeMap::new();
            record_backend_options(&mut options, backend, &target, &target);
            assert_eq!(
                options.get("dorn.msbuild-driver").map(String::as_str),
                expected
            );
        }
    }

    #[test]
    fn elf_recipe_revision_invalidates_old_cache_keys() {
        let mut input = BuildKeyInput {
            package: PackageId {
                name: "test".parse().unwrap(),
                version: "1.0.0".parse().unwrap(),
                source: SourceId::default_registry(),
            },
            source_checksum: Digest::of(b"same source"),
            abi_fingerprint: Digest::of(b"same ABI"),
            options: BTreeMap::from([("dorn.backend".into(), "recipe".into())]),
            dependency_keys: Vec::new(),
        };
        let stale_key = BuildKey::compute(&input);
        let target = "x86_64-linux-gnu".parse().unwrap();
        record_backend_options(&mut input.options, "recipe", &target, &target);
        assert_eq!(input.options["dorn.elf-rpath"], "origin-v1");
        assert_ne!(BuildKey::compute(&input), stale_key);
    }

    #[test]
    fn msvc_recipe_revision_only_invalidates_affected_build_keys() {
        let package = PackageId {
            name: "test".parse().unwrap(),
            version: Version::new(1, 0, 0),
            source: SourceId::default_registry(),
        };
        let checksum = Digest::of(b"same source");
        for (target, family, backend, changes_key) in [
            ("x86_64-windows-msvc", CompilerFamily::Msvc, "recipe", true),
            (
                "x86_64-windows-msvc",
                CompilerFamily::ClangCl,
                "recipe",
                true,
            ),
            (
                "x86_64-windows-msvc",
                CompilerFamily::Clang,
                "recipe",
                false,
            ),
            ("x86_64-windows-gnu", CompilerFamily::Gcc, "recipe", false),
            ("x86_64-windows-msvc", CompilerFamily::Msvc, "cmake", false),
            ("x86_64-linux-gnu", CompilerFamily::Gcc, "recipe", false),
        ] {
            let toolchain = Toolchain {
                compiler: CompilerId {
                    family,
                    version: Version::new(20, 0, 0),
                },
                cc: "cc".into(),
                cxx: None,
                linker: None,
                archiver: None,
                target: target.parse().unwrap(),
                runtime: None,
                cxx_stdlib: None,
                apple_sdk: None,
            };
            let summary = PackageSummary {
                id: package.clone(),
                checksum,
                sha256: None,
                download_url: None,
                dependencies: Vec::new(),
                features: BTreeMap::new(),
                build: dorn_core::PackageBuild {
                    backend: backend.into(),
                    ..Default::default()
                },
                language: None,
            };
            let mut input = BuildKeyInput {
                package: package.clone(),
                source_checksum: checksum,
                abi_fingerprint: Digest::of(b"same ABI"),
                options: build_config(summary, &toolchain, "release", None).options,
                dependency_keys: Vec::new(),
            };
            let revised_key = BuildKey::compute(&input);
            let revision = input.options.remove("dorn.msvc-recipe-driver");
            assert_eq!(revision.as_deref(), changes_key.then_some("1"));
            assert_eq!(revised_key != BuildKey::compute(&input), changes_key);
        }
    }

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
                options: BTreeMap::from([("dorn.backend".into(), backend.into())]),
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
            apple_sdk: None,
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
