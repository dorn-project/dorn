use std::{
    ffi::{OsStr, OsString},
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use dorn_abi::CompilerFamily;
use dorn_core::{Arch, Env, Os};
use dorn_toolchain::{ProbeEnv, Toolchain, macos_version};

use crate::{BuildBackend, BuildContext, Error};

pub struct CMakeBackend;

impl BuildBackend for CMakeBackend {
    fn name(&self) -> &'static str {
        "cmake"
    }

    fn configure(&self, ctx: &BuildContext) -> Result<(), Error> {
        let mut args = configure_args(ctx, |name| resolve_sdk(&ctx.env, name))?;
        if let Some(arch) = ctx.cross_arch()? {
            fs::create_dir_all(&ctx.build_dir)?;
            let file = ctx.build_dir.join("dorn-toolchain.cmake");
            fs::write(&file, toolchain_file(ctx, arch))?;
            args.push(define("CMAKE_TOOLCHAIN_FILE", file));
        }
        run(ctx, "cmake", "configure", args, |cmd| {
            cross_pkg_config(ctx, cmd)
        })
    }

    fn build(&self, ctx: &BuildContext) -> Result<(), Error> {
        run(
            ctx,
            "cmake",
            "build",
            [
                "--build".into(),
                ctx.build_dir.as_os_str().into(),
                "--config".into(),
                profile(ctx).into(),
                "--parallel".into(),
                ctx.jobs.to_string().into(),
            ],
            |cmd| cross_pkg_config(ctx, cmd),
        )
    }

    fn install(&self, ctx: &BuildContext) -> Result<(), Error> {
        run(
            ctx,
            "cmake",
            "install",
            [
                "--install".into(),
                ctx.build_dir.as_os_str().into(),
                "--config".into(),
                profile(ctx).into(),
            ],
            |cmd| cross_pkg_config(ctx, cmd),
        )
    }
}

fn cross_pkg_config(ctx: &BuildContext, cmd: &mut Command) -> io::Result<()> {
    if ctx.toolchain.target.os == Os::Macos && ctx.host != ctx.toolchain.target {
        let dirs = ctx
            .dependency_prefixes
            .iter()
            .flat_map(|prefix| [prefix.join("lib/pkgconfig"), prefix.join("share/pkgconfig")]);
        cmd.env_remove("PKG_CONFIG_PATH").env(
            "PKG_CONFIG_LIBDIR",
            std::env::join_paths(dirs).map_err(io::Error::other)?,
        );
    }
    Ok(())
}

fn profile(ctx: &BuildContext) -> &'static str {
    if ctx.profile.eq_ignore_ascii_case("debug") {
        "Debug"
    } else {
        "Release"
    }
}

fn define(key: &str, value: impl AsRef<OsStr>) -> OsString {
    let mut arg = OsString::from(format!("-D{key}="));
    arg.push(value);
    arg
}

pub(crate) fn quote(value: &str) -> String {
    let mut equals = String::new();
    while value.contains(&format!("]{equals}]")) {
        equals.push('=');
    }
    format!("[{equals}[{value}]{equals}]")
}

pub(crate) const FIND_ROOT_MODES: &str = concat!(
    "set(CMAKE_FIND_ROOT_PATH_MODE_PROGRAM NEVER)\n",
    "set(CMAKE_FIND_ROOT_PATH_MODE_LIBRARY ONLY)\n",
    "set(CMAKE_FIND_ROOT_PATH_MODE_INCLUDE ONLY)\n",
    "set(CMAKE_FIND_ROOT_PATH_MODE_PACKAGE ONLY)\n",
    "set(CMAKE_CROSSCOMPILING_EMULATOR \"\")\n",
);

/// System and compiler settings shared by build and IDE toolchain files.
pub(crate) fn toolchain_header(toolchain: &Toolchain, cross_arch: Option<&str>) -> String {
    use std::fmt::Write;

    let mut text = String::new();
    if let Some(arch) = cross_arch {
        let system = if toolchain.target.os == Os::Macos {
            "Darwin"
        } else {
            "Linux"
        };
        text = format!("set(CMAKE_SYSTEM_NAME {system})\nset(CMAKE_SYSTEM_PROCESSOR {arch})\n");
    }
    for (key, path) in [
        ("CMAKE_C_COMPILER", Some(&toolchain.cc)),
        (
            "CMAKE_CXX_COMPILER",
            Some(toolchain.cxx.as_ref().unwrap_or(&toolchain.cc)),
        ),
        ("CMAKE_AR", toolchain.archiver.as_ref()),
    ] {
        if let Some(path) = path {
            writeln!(text, "set({key} {})", quote(&path.to_string_lossy())).unwrap();
        }
    }
    text
}

fn toolchain_file(ctx: &BuildContext, arch: &str) -> String {
    use std::fmt::Write;

    let darwin = ctx.toolchain.target.os == Os::Macos;
    let mut text = toolchain_header(&ctx.toolchain, Some(arch));
    let mut roots = ctx
        .dependency_prefixes
        .iter()
        .map(PathBuf::as_path)
        .chain(ctx.darwin_sdk_path())
        .peekable();
    let roots = if darwin && roots.peek().is_none() {
        quote(&ctx.install_dir.to_string_lossy().replace(';', "\\;"))
    } else {
        roots
            .map(|path| quote(&path.to_string_lossy().replace(';', "\\;")))
            .collect::<Vec<_>>()
            .join(" ")
    };
    writeln!(text, "set(CMAKE_FIND_ROOT_PATH {roots})").unwrap();
    text.push_str(FIND_ROOT_MODES);
    if darwin {
        text.push_str("set(PKG_CONFIG_USE_CMAKE_PREFIX_PATH FALSE)\n");
    }
    text
}

fn resolve_sdk(env: &ProbeEnv, name: &str) -> Option<PathBuf> {
    let output = Command::new(env.find_program(Path::new("xcrun"))?)
        .args(["--sdk", name, "--show-sdk-path"])
        .env_clear()
        .envs(&env.vars)
        .env("PATH", std::env::join_paths(&env.path_dirs).ok()?)
        .output()
        .ok()?;
    let path = String::from_utf8(output.stdout).ok()?;
    (output.status.success() && !path.trim().is_empty()).then(|| PathBuf::from(path.trim()))
}

fn configure_args(
    ctx: &BuildContext,
    resolve_sdk: impl Fn(&str) -> Option<PathBuf>,
) -> Result<Vec<OsString>, Error> {
    let prefixes = ctx
        .dependency_prefixes
        .iter()
        .map(|path| {
            if cfg!(windows) {
                path.to_string_lossy()
                    .replace('\\', "/")
                    .replace(';', "\\;")
            } else {
                path.to_string_lossy().replace(';', "\\;")
            }
        })
        .collect::<Vec<_>>()
        .join(";");
    let shared = ctx.options.get("shared").map_or("OFF", String::as_str);
    let mut args = vec![
        "-S".into(),
        ctx.source_dir.as_os_str().into(),
        "-B".into(),
        ctx.build_dir.as_os_str().into(),
        define("CMAKE_BUILD_TYPE", profile(ctx)),
        define("CMAKE_INSTALL_PREFIX", &ctx.install_dir),
        define("CMAKE_C_COMPILER", &ctx.toolchain.cc),
        define("CMAKE_PREFIX_PATH", prefixes),
        define("BUILD_SHARED_LIBS", shared),
    ];
    if let Some(cxx) = &ctx.toolchain.cxx {
        args.push(define("CMAKE_CXX_COMPILER", cxx));
    }
    match ctx.toolchain.target.os {
        Os::Linux => args.push(define("CMAKE_INSTALL_RPATH", "$ORIGIN/../lib")),
        Os::Macos => args.extend([
            define("CMAKE_MACOSX_RPATH", "ON"),
            define("CMAKE_INSTALL_NAME_DIR", "@rpath"),
            define("CMAKE_INSTALL_RPATH", "@loader_path/../lib"),
        ]),
        _ => {}
    }
    let mut windows_sdk = None;
    if let Some(ninja) = ctx.env.find_program(Path::new("ninja")) {
        args.extend([
            "-G".into(),
            "Ninja".into(),
            define("CMAKE_MAKE_PROGRAM", ninja),
        ]);
    } else if ctx.toolchain.target.os == Os::Windows
        && ctx.toolchain.target.env == Env::Msvc
        && ctx.env.vars.iter().all(|(name, value)| {
            !name.eq_ignore_ascii_case("CMAKE_GENERATOR") || value.starts_with("Visual Studio ")
        })
    {
        if ctx.toolchain.compiler.family == CompilerFamily::ClangCl {
            return Err(Error::ConfigureOption {
                option: "CMAKE_GENERATOR".into(),
                reason: "clang-cl requires the Ninja generator; install Ninja on PATH".into(),
            });
        }
        let platform = match ctx.toolchain.target.arch {
            Arch::Aarch64 => Some("ARM64"),
            Arch::X86_64 => Some("x64"),
            Arch::Other(_) => None,
        };
        if let Some(platform) = platform {
            args.extend(["-A".into(), platform.into()]);
        }
        if let Some((vc, sdk)) = ctx
            .options
            .get("dorn.msvc-toolset")
            .and_then(|identity| identity.strip_prefix("vc="))
            .and_then(|identity| identity.split_once(";sdk="))
        {
            args.extend(["-T".into(), format!("version={vc}").into()]);
            if sdk != "none" {
                args.push(define("CMAKE_SYSTEM_VERSION", sdk));
                windows_sdk = Some(sdk);
            }
        }
    }
    let darwin = ctx.darwin_target();
    let min_os = darwin.map(|(_, min_os)| min_os.to_string());
    for (key, value) in &ctx.options {
        let Some(name) = key.strip_prefix("cmake.") else {
            continue;
        };
        let (variable, _) = name.split_once(':').unwrap_or((name, ""));
        if let Some((arch, _)) = darwin {
            if variable.starts_with("CMAKE_")
                && variable
                    .split_once("_FLAGS")
                    .is_some_and(|(_, suffix)| suffix.is_empty() || suffix.starts_with('_'))
            {
                check_darwin_arch_flags(key, value, arch)?;
            }
        }
        let selected = match variable {
            "CMAKE_SYSTEM_VERSION" => windows_sdk.map(OsStr::new),
            "CMAKE_OSX_ARCHITECTURES" => darwin.map(|(arch, _)| OsStr::new(arch)),
            "CMAKE_OSX_DEPLOYMENT_TARGET" => min_os.as_deref().map(OsStr::new),
            "CMAKE_OSX_SYSROOT" => ctx.darwin_sdk_path().map(Path::as_os_str),
            _ => None,
        };
        if let Some(selected) = selected {
            let equivalent = OsStr::new(value) == selected
                || match variable {
                    "CMAKE_OSX_DEPLOYMENT_TARGET" => {
                        let parsed = macos_version(value);
                        parsed.as_ref() == darwin.map(|(_, min_os)| min_os)
                    }
                    "CMAKE_OSX_SYSROOT" => {
                        value
                            .as_bytes()
                            .first()
                            .is_some_and(u8::is_ascii_alphanumeric)
                            && value
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                            && resolve_sdk(value).as_deref().map(Path::as_os_str) == Some(selected)
                    }
                    _ => false,
                };
            if !equivalent {
                return Err(Error::ConfigureOption {
                    option: key.clone(),
                    reason: format!(
                        "package requests {value:?}, but the toolchain selected {selected:?}"
                    ),
                });
            }
        } else {
            args.push(define(name, value));
        }
    }
    args.extend(ctx.options.keys().filter_map(|key| {
        let name = key
            .strip_prefix("feature.")?
            .to_ascii_uppercase()
            .replace('-', "_");
        Some(define(&format!("DORN_FEATURE_{name}"), "ON"))
    }));
    args.push(define("CMAKE_EXPORT_COMPILE_COMMANDS", "ON"));
    if let (Some((arch, _)), Some(min_os)) = (darwin, min_os) {
        args.extend([
            define("CMAKE_OSX_ARCHITECTURES", arch),
            define("CMAKE_OSX_DEPLOYMENT_TARGET", min_os),
        ]);
    }
    if let Some(sdk) = ctx.darwin_sdk_path() {
        args.push(define("CMAKE_OSX_SYSROOT", sdk));
    }
    Ok(args)
}

fn check_darwin_arch_flags(option: &str, value: &str, arch: &str) -> Result<(), Error> {
    let invalid = |reason| Error::ConfigureOption {
        option: option.into(),
        reason,
    };
    let flags = shlex::split(value)
        .ok_or_else(|| invalid("expected a list of compiler arguments".into()))?;
    let mut args = flags.iter().map(String::as_str);
    while let Some(flag) = args.next() {
        let requested = if flag == "-arch" {
            args.next()
        } else if let Some(requested) = flag.strip_prefix("-arch=") {
            Some(requested)
        } else {
            continue;
        };
        if requested != Some(arch) {
            return Err(invalid(format!(
                "package -arch requests {requested:?}, but the toolchain selected {arch:?}"
            )));
        }
    }
    Ok(())
}

pub(super) fn run(
    ctx: &BuildContext,
    program: &'static str,
    phase: &'static str,
    args: impl IntoIterator<Item = OsString>,
    configure_env: impl FnOnce(&mut Command) -> io::Result<()>,
) -> Result<(), Error> {
    let executable = ctx
        .env
        .find_program(Path::new(program))
        .ok_or(Error::ProgramNotFound(program))?;
    run_program(ctx, &executable, program, phase, args, configure_env)
}

pub(super) fn run_program(
    ctx: &BuildContext,
    executable: &Path,
    program: &'static str,
    phase: &'static str,
    args: impl IntoIterator<Item = OsString>,
    configure_env: impl FnOnce(&mut Command) -> io::Result<()>,
) -> Result<(), Error> {
    let path = ctx.build_dir.join(format!("dorn-{phase}.log"));
    let io_error = |source| Error::CommandIo {
        program,
        phase,
        log: path.clone(),
        source,
    };
    fs::create_dir_all(&ctx.build_dir).map_err(io_error)?;
    let log = File::create(&path).map_err(io_error)?;
    let stderr = log.try_clone().map_err(io_error)?;
    let search_path = std::env::join_paths(&ctx.env.path_dirs)
        .map_err(io::Error::other)
        .map_err(io_error)?;
    let mut command = Command::new(executable);
    command
        .args(args)
        .env_clear()
        .envs(&ctx.env.vars)
        .env("PATH", search_path)
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(stderr));
    if let Some(sdk) = ctx.darwin_sdk_path() {
        command.env("SDKROOT", sdk);
    }
    configure_env(&mut command).map_err(io_error)?;
    let status = command.status().map_err(io_error)?;
    if !status.success() {
        let bytes = fs::read(&path).map_err(io_error)?;
        let text = String::from_utf8_lossy(&bytes);
        let tail = text
            .lines()
            .skip(text.lines().count().saturating_sub(40))
            .collect::<Vec<_>>()
            .join("\n");
        return Err(Error::CommandFailed {
            program,
            phase,
            log: path,
            status,
            tail,
        });
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use dorn_abi::{AbiProfile, CRuntime, CompilerFamily, CompilerId, CxxStdlib};
    use dorn_core::{Target, Version};
    use dorn_toolchain::{ProbeEnv, Toolchain};

    use super::*;

    pub(crate) fn context(dir: &Path) -> BuildContext {
        let compiler = CompilerId {
            family: CompilerFamily::Gcc,
            version: Version::new(14, 0, 0),
        };
        let target: Target = "x86_64-linux-gnu".parse().unwrap();
        let runtime = CRuntime::Glibc {
            min: Version::new(2, 35, 0),
        };
        BuildContext {
            package: dorn_core::PackageId {
                name: "test".parse().unwrap(),
                version: dorn_core::Version::new(1, 0, 0),
                source: dorn_core::SourceId::default_registry(),
            },
            source_dir: dir.join("src with spaces"),
            build_dir: dir.join("build"),
            install_dir: dir.join("install"),
            host: target.clone(),
            toolchain: Toolchain {
                compiler: compiler.clone(),
                cc: "gcc".into(),
                cxx: Some("g++".into()),
                linker: None,
                archiver: None,
                target: target.clone(),
                runtime: Some(runtime.clone()),
                cxx_stdlib: None,
                apple_sdk: None,
            },
            abi: AbiProfile {
                target,
                compiler,
                cxx_stdlib: CxxStdlib::Libstdcxx,
                c_runtime: runtime,
                cxx_standard: None,
                build_profile: "debug".into(),
                flags: Default::default(),
            },
            profile: "debug".into(),
            options: [("cmake.X".into(), "two words".into())].into(),
            dependency_prefixes: ["prefix a".into(), "prefix b".into()].into(),
            env: ProbeEnv::default(),
            allow_unsandboxed: false,
            recipe: None,
            jobs: 3,
        }
    }

    #[test]
    fn builds_cmake_argv_without_shell_parsing() {
        let mut ctx = context(Path::new("somewhere"));
        ctx.options.insert("feature.fast-mode".into(), "ON".into());
        let args = configure_args(&ctx, |_| None).unwrap();
        for arg in [
            "-DCMAKE_BUILD_TYPE=Debug",
            "-DCMAKE_C_COMPILER=gcc",
            "-DCMAKE_CXX_COMPILER=g++",
            "-DBUILD_SHARED_LIBS=OFF",
            "-DCMAKE_PREFIX_PATH=prefix a;prefix b",
            "-DX=two words",
            "-DDORN_FEATURE_FAST_MODE=ON",
        ] {
            assert!(args.contains(&OsString::from(arg)), "{arg}");
        }
        assert_eq!(args[1], ctx.source_dir.as_os_str());
        assert!(matches!(
            CMakeBackend.configure(&ctx),
            Err(Error::ProgramNotFound("cmake"))
        ));
    }

    #[test]
    fn uses_target_platform_for_the_visual_studio_generator() {
        let mut ctx = context(Path::new("somewhere"));
        for (target, platform) in [
            ("aarch64-windows-msvc", "ARM64"),
            ("x86_64-windows-msvc", "x64"),
        ] {
            ctx.toolchain.target = target.parse().unwrap();
            assert!(
                configure_args(&ctx, |_| None)
                    .unwrap()
                    .windows(2)
                    .any(|args| args == ["-A", platform]),
                "{target} must configure for {platform}"
            );
        }
        ctx.env
            .vars
            .insert("CMAKE_GENERATOR".into(), "NMake Makefiles".into());
        assert!(
            !configure_args(&ctx, |_| None)
                .unwrap()
                .iter()
                .any(|arg| arg == "-A")
        );
    }

    #[test]
    fn visual_studio_uses_selected_msvc_versions() {
        let mut ctx = context(Path::new("somewhere"));
        ctx.toolchain.target = "x86_64-windows-msvc".parse().unwrap();
        ctx.toolchain.compiler.family = CompilerFamily::Msvc;
        ctx.options.insert(
            "dorn.msvc-toolset".into(),
            "vc=14.44.35207;sdk=10.0.22621.0".into(),
        );
        let args = configure_args(&ctx, |_| None).unwrap();
        assert!(
            args.windows(2)
                .any(|args| args == ["-T", "version=14.44.35207"])
        );
        assert!(
            args.iter()
                .any(|arg| arg == "-DCMAKE_SYSTEM_VERSION=10.0.22621.0")
        );
        ctx.options.insert(
            "cmake.CMAKE_SYSTEM_VERSION:STRING".into(),
            "10.0.99999.0".into(),
        );
        assert!(matches!(
            configure_args(&ctx, |_| None),
            Err(Error::ConfigureOption { option, .. }) if option == "cmake.CMAKE_SYSTEM_VERSION:STRING"
        ));
    }

    #[test]
    fn visual_studio_rejects_clang_cl_without_ninja() {
        let mut ctx = context(Path::new("somewhere"));
        ctx.toolchain.target = "x86_64-windows-msvc".parse().unwrap();
        ctx.toolchain.compiler.family = CompilerFamily::ClangCl;
        assert!(matches!(
            configure_args(&ctx, |_| None),
            Err(Error::ConfigureOption { option, reason })
                if option == "CMAKE_GENERATOR" && reason.contains("clang-cl requires the Ninja generator")
        ));
    }

    #[test]
    fn darwin_argv_uses_the_selected_candidate() {
        let mut ctx = context(Path::new("somewhere"));
        assert!(ctx.darwin_target().is_none());
        ctx.toolchain.runtime = Some(CRuntime::Darwin {
            min_os: Version::new(12, 3, 0),
        });
        for (target, arch) in [("aarch64-macos", "arm64"), ("x86_64-macos", "x86_64")] {
            ctx.toolchain.target = target.parse().unwrap();
            let args = configure_args(&ctx, |_| None).unwrap();
            assert_eq!(
                args[args.len() - 2..],
                [
                    OsString::from(format!("-DCMAKE_OSX_ARCHITECTURES={arch}")),
                    OsString::from("-DCMAKE_OSX_DEPLOYMENT_TARGET=12.3.0"),
                ]
            );
        }
        ctx.toolchain.apple_sdk = Some(dorn_toolchain::AppleSdk {
            path: "/SDKs/macOS Test.sdk".into(),
            version: Version::new(26, 5, 0),
            deployment_target: Version::new(12, 3, 0),
            libtool: None,
        });
        assert_eq!(
            configure_args(&ctx, |_| None).unwrap().last().unwrap(),
            "-DCMAKE_OSX_SYSROOT=/SDKs/macOS Test.sdk"
        );
        for (option, identical, conflict) in [
            ("cmake.CMAKE_OSX_ARCHITECTURES", "x86_64", "arm64"),
            (
                "cmake.CMAKE_OSX_DEPLOYMENT_TARGET:STRING",
                "12.3.0",
                "11.0.0",
            ),
            (
                "cmake.CMAKE_OSX_SYSROOT",
                "/SDKs/macOS Test.sdk",
                "other.sdk",
            ),
        ] {
            let defaults = configure_args(&ctx, |_| None).unwrap();
            ctx.options.insert(option.into(), identical.into());
            assert_eq!(configure_args(&ctx, |_| None).unwrap(), defaults);
            ctx.options.insert(option.into(), conflict.into());
            assert!(matches!(
                CMakeBackend.configure(&ctx),
                Err(Error::ConfigureOption { option: key, reason })
                    if key == option && reason.contains(conflict) && reason.contains(identical)
            ));
            ctx.options.remove(option);
        }
        let defaults = configure_args(&ctx, |_| None).unwrap();
        ctx.options
            .insert("cmake.CMAKE_OSX_DEPLOYMENT_TARGET".into(), "12.3".into());
        assert_eq!(configure_args(&ctx, |_| None).unwrap(), defaults);
        let key = "cmake.CMAKE_OSX_SYSROOT";
        ctx.options.insert(key.into(), "macosx".into());
        let sdk = |name: &str| match name {
            "macosx" => Some("/SDKs/macOS Test.sdk".into()),
            "iphoneos" => Some("/SDKs/iPhoneOS.sdk".into()),
            _ => None,
        };
        assert_eq!(configure_args(&ctx, sdk).unwrap(), defaults);
        ctx.options.insert(key.into(), "iphoneos".into());
        assert!(
            matches!(configure_args(&ctx, sdk), Err(Error::ConfigureOption { option, .. }) if option == key)
        );
    }

    #[test]
    fn cmake_rejects_a_conflicting_darwin_arch_inside_flags() {
        let mut ctx = context(Path::new("somewhere"));
        ctx.toolchain.target = "aarch64-macos".parse().unwrap();
        ctx.toolchain.runtime = Some(CRuntime::Darwin {
            min_os: Version::new(12, 3, 0),
        });
        for option in [
            "CMAKE_C_FLAGS",
            "CMAKE_C_FLAGS_RELEASE:STRING",
            "CMAKE_CXX_FLAGS",
        ] {
            let key = format!("cmake.{option}");
            ctx.options.insert(key.clone(), "-O2 -arch 'arm64'".into());
            assert!(
                configure_args(&ctx, |_| None)
                    .unwrap()
                    .contains(&define(option, "-O2 -arch 'arm64'"))
            );
            ctx.options
                .insert(key.clone(), "-arch arm64 -arch x86_64".into());
            assert!(
                matches!(configure_args(&ctx, |_| None), Err(Error::ConfigureOption { option, reason })
                if option == key && reason.contains("x86_64"))
            );
            ctx.options.remove(&key);
        }
    }

    #[cfg(unix)]
    #[test]
    fn autotools_rejects_windows_targets_before_running_programs() {
        let mut ctx = context(Path::new("somewhere"));
        ctx.toolchain.target = "x86_64-windows-msvc".parse().unwrap();
        let backend = crate::AutotoolsBackend;
        for result in [
            backend.configure(&ctx),
            backend.build(&ctx),
            backend.install(&ctx),
        ] {
            assert!(matches!(
                result,
                Err(Error::UnsupportedPlatform("autotools"))
            ));
        }
    }

    #[test]
    fn cross_configuration_isolates_target_search_and_disables_execution() {
        let temp = tempfile::tempdir().unwrap();
        let mut ctx = context(temp.path());
        ctx.toolchain.target = "aarch64-linux-gnu".parse().unwrap();
        assert!(matches!(
            CMakeBackend.configure(&ctx),
            Err(Error::ProgramNotFound("cmake"))
        ));
        let cmake = fs::read_to_string(ctx.build_dir.join("dorn-toolchain.cmake")).unwrap();
        for setting in [
            "set(CMAKE_SYSTEM_NAME Linux)",
            "set(CMAKE_SYSTEM_PROCESSOR aarch64)",
            "set(CMAKE_FIND_ROOT_PATH [[prefix a]] [[prefix b]])",
            "set(CMAKE_FIND_ROOT_PATH_MODE_PROGRAM NEVER)",
            "set(CMAKE_FIND_ROOT_PATH_MODE_LIBRARY ONLY)",
            "set(CMAKE_FIND_ROOT_PATH_MODE_INCLUDE ONLY)",
            "set(CMAKE_CROSSCOMPILING_EMULATOR \"\")",
        ] {
            assert!(cmake.contains(setting), "{cmake}");
        }
        ctx.dependency_prefixes.clear();
        assert!(matches!(
            crate::MesonBackend.configure(&ctx),
            Err(Error::ProgramNotFound("meson"))
        ));
        let meson = fs::read_to_string(ctx.build_dir.join("dorn-cross.ini")).unwrap();
        assert!(meson.contains("cpu_family = 'aarch64'\n"));
        assert!(meson.contains("needs_exe_wrapper = true\npkg_config_libdir = ['/dev/null']"));
        ctx.toolchain.target = "aarch64-macos".parse().unwrap();
        assert!(matches!(
            CMakeBackend.configure(&ctx),
            Err(Error::UnsupportedCross { .. })
        ));
        ctx.host = "x86_64-macos".parse().unwrap();
        assert!(matches!(
            CMakeBackend.configure(&ctx),
            Err(Error::ProgramNotFound("cmake"))
        ));
        let cmake = fs::read_to_string(ctx.build_dir.join("dorn-toolchain.cmake")).unwrap();
        assert!(cmake.contains("set(CMAKE_SYSTEM_NAME Darwin)"));
        assert!(cmake.contains("set(CMAKE_SYSTEM_PROCESSOR arm64)"));
        assert!(cmake.contains("set(CMAKE_FIND_ROOT_PATH_MODE_PACKAGE ONLY)"));
        assert!(cmake.contains("set(PKG_CONFIG_USE_CMAKE_PREFIX_PATH FALSE)"));
        assert!(cmake.contains(&format!(
            "set(CMAKE_FIND_ROOT_PATH [[{}]])",
            ctx.install_dir.display()
        )));
    }

    #[test]
    fn darwin_cmake_cross_pkg_config_uses_only_dependency_prefixes() {
        let mut ctx = context(Path::new("somewhere"));
        ctx.host = "aarch64-macos".parse().unwrap();
        ctx.toolchain.target = ctx.host.clone();
        let mut cmd = Command::new("cmake");
        cross_pkg_config(&ctx, &mut cmd).unwrap();
        assert_eq!(cmd.get_envs().count(), 0);

        ctx.toolchain.target = "x86_64-macos".parse().unwrap();
        cross_pkg_config(&ctx, &mut cmd).unwrap();
        let env: std::collections::BTreeMap<_, _> = cmd.get_envs().collect();
        assert_eq!(env[OsStr::new("PKG_CONFIG_PATH")], None);
        let dirs: Vec<_> =
            std::env::split_paths(env[OsStr::new("PKG_CONFIG_LIBDIR")].unwrap()).collect();
        assert_eq!(
            dirs,
            [
                PathBuf::from("prefix a/lib/pkgconfig"),
                PathBuf::from("prefix a/share/pkgconfig"),
                PathBuf::from("prefix b/lib/pkgconfig"),
                PathBuf::from("prefix b/share/pkgconfig"),
            ]
        );

        ctx.dependency_prefixes.clear();
        cross_pkg_config(&ctx, &mut cmd).unwrap();
        assert!(
            cmd.get_envs().any(|(key, value)| {
                key == "PKG_CONFIG_LIBDIR" && value == Some(OsStr::new(""))
            })
        );
    }

    #[cfg(unix)]
    #[test]
    fn preserves_complete_log_and_limits_the_error_tail() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().unwrap();
        let cmake = temp.path().join("cmake");
        let mut script = String::from("#!/bin/sh\n");
        for line in 1..=43 {
            script.push_str(&format!("echo 'line {line}'\n"));
        }
        script.push_str("echo failure >&2\nexit 3\n");
        fs::write(&cmake, script).unwrap();
        fs::set_permissions(cmake, fs::Permissions::from_mode(0o755)).unwrap();
        let mut ctx = context(temp.path());
        ctx.env.path_dirs.push(temp.path().into());
        match CMakeBackend.build(&ctx) {
            Err(Error::CommandFailed {
                program: "cmake",
                phase: "build",
                log,
                status,
                tail,
            }) => {
                assert_eq!(status.code(), Some(3));
                assert_eq!(log, ctx.build_dir.join("dorn-build.log"));
                assert!(fs::read_to_string(log).unwrap().starts_with("line 1\n"));
                assert!(tail.starts_with("line 5\n"));
                assert!(tail.ends_with("\nfailure"));
                assert_eq!(tail.lines().count(), 40);
            }
            result => panic!("expected command failure: {result:?}"),
        }
    }
}
