use std::{
    ffi::{OsStr, OsString},
    fs::{self, File},
    io,
    path::Path,
    process::{Command, Stdio},
};

use boba_abi::CRuntime;
use boba_core::{Arch, Env, Os};

use crate::{BuildBackend, BuildContext, Error};

pub struct CMakeBackend;

impl BuildBackend for CMakeBackend {
    fn name(&self) -> &'static str {
        "cmake"
    }

    fn configure(&self, ctx: &BuildContext) -> Result<(), Error> {
        let mut args = configure_args(ctx);
        if let Some(arch) = ctx.cross_arch()? {
            fs::create_dir_all(&ctx.build_dir)?;
            let file = ctx.build_dir.join("boba-toolchain.cmake");
            fs::write(&file, toolchain_file(ctx, arch))?;
            args.push(define("CMAKE_TOOLCHAIN_FILE", file));
        }
        run(ctx, "cmake", "configure", args, |_| Ok(()))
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
            |_| Ok(()),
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
            |_| Ok(()),
        )
    }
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

fn toolchain_file(ctx: &BuildContext, arch: &str) -> String {
    use std::fmt::Write;

    let quote = |value: &str| {
        let mut equals = String::new();
        while value.contains(&format!("]{equals}]")) {
            equals.push('=');
        }
        format!("[{equals}[{value}]{equals}]")
    };
    let mut text = format!("set(CMAKE_SYSTEM_NAME Linux)\nset(CMAKE_SYSTEM_PROCESSOR {arch})\n");
    for (key, path) in [
        ("CMAKE_C_COMPILER", Some(&ctx.toolchain.cc)),
        (
            "CMAKE_CXX_COMPILER",
            Some(ctx.toolchain.cxx.as_ref().unwrap_or(&ctx.toolchain.cc)),
        ),
        ("CMAKE_AR", ctx.toolchain.archiver.as_ref()),
    ] {
        if let Some(path) = path {
            writeln!(text, "set({key} {})", quote(&path.to_string_lossy())).unwrap();
        }
    }
    let roots = ctx
        .dependency_prefixes
        .iter()
        .map(|path| quote(&path.to_string_lossy().replace(';', "\\;")))
        .collect::<Vec<_>>()
        .join(" ");
    writeln!(text, "set(CMAKE_FIND_ROOT_PATH {roots})").unwrap();
    text.push_str(concat!(
        "set(CMAKE_FIND_ROOT_PATH_MODE_PROGRAM NEVER)\n",
        "set(CMAKE_FIND_ROOT_PATH_MODE_LIBRARY ONLY)\n",
        "set(CMAKE_FIND_ROOT_PATH_MODE_INCLUDE ONLY)\n",
        "set(CMAKE_FIND_ROOT_PATH_MODE_PACKAGE ONLY)\n",
        "set(CMAKE_CROSSCOMPILING_EMULATOR \"\")\n",
    ));
    text
}

fn configure_args(ctx: &BuildContext) -> Vec<OsString> {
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
    if ctx.toolchain.target.os == Os::Linux {
        args.push(define("CMAKE_INSTALL_RPATH", "$ORIGIN/../lib"));
    }
    if let CRuntime::Darwin { min_os } = &ctx.abi.c_runtime {
        args.push(define("CMAKE_OSX_DEPLOYMENT_TARGET", min_os.to_string()));
    }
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
        let platform = match ctx.toolchain.target.arch {
            Arch::Aarch64 => Some("ARM64"),
            Arch::X86_64 => Some("x64"),
            Arch::Other(_) => None,
        };
        if let Some(platform) = platform {
            args.extend(["-A".into(), platform.into()]);
        }
    }
    args.extend(
        ctx.options
            .iter()
            .filter_map(|(key, value)| key.strip_prefix("cmake.").map(|name| define(name, value))),
    );
    args.extend(ctx.options.keys().filter_map(|key| {
        let name = key
            .strip_prefix("feature.")?
            .to_ascii_uppercase()
            .replace('-', "_");
        Some(define(&format!("BOBA_FEATURE_{name}"), "ON"))
    }));
    args.push(define("CMAKE_EXPORT_COMPILE_COMMANDS", "ON"));
    args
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
    let path = ctx.build_dir.join(format!("boba-{phase}.log"));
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
mod tests {
    use boba_abi::{AbiProfile, CompilerFamily, CompilerId, CxxStdlib};
    use boba_core::{Target, Version};
    use boba_toolchain::{ProbeEnv, Toolchain};

    use super::*;

    fn context(dir: &Path) -> BuildContext {
        let compiler = CompilerId {
            family: CompilerFamily::Gcc,
            version: Version::new(14, 0, 0),
        };
        let target: Target = "x86_64-linux-gnu".parse().unwrap();
        let runtime = CRuntime::Glibc {
            min: Version::new(2, 35, 0),
        };
        BuildContext {
            package: boba_core::PackageId {
                name: "test".parse().unwrap(),
                version: boba_core::Version::new(1, 0, 0),
                source: boba_core::SourceId::default_registry(),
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
            jobs: 3,
        }
    }

    #[test]
    fn builds_cmake_argv_without_shell_parsing() {
        let mut ctx = context(Path::new("somewhere"));
        ctx.options.insert("feature.fast-mode".into(), "ON".into());
        let args = configure_args(&ctx);
        for arg in [
            "-DCMAKE_BUILD_TYPE=Debug",
            "-DCMAKE_C_COMPILER=gcc",
            "-DCMAKE_CXX_COMPILER=g++",
            "-DBUILD_SHARED_LIBS=OFF",
            "-DCMAKE_PREFIX_PATH=prefix a;prefix b",
            "-DX=two words",
            "-DBOBA_FEATURE_FAST_MODE=ON",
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
                configure_args(&ctx)
                    .windows(2)
                    .any(|args| args == ["-A", platform]),
                "{target} must configure for {platform}"
            );
        }
        ctx.env
            .vars
            .insert("CMAKE_GENERATOR".into(), "NMake Makefiles".into());
        assert!(!configure_args(&ctx).iter().any(|arg| arg == "-A"));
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
        let cmake = fs::read_to_string(ctx.build_dir.join("boba-toolchain.cmake")).unwrap();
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
        let meson = fs::read_to_string(ctx.build_dir.join("boba-cross.ini")).unwrap();
        assert!(meson.contains("cpu_family = 'aarch64'\n"));
        assert!(meson.contains("needs_exe_wrapper = true\npkg_config_libdir = []"));
        ctx.toolchain.target = "aarch64-macos".parse().unwrap();
        assert!(matches!(
            CMakeBackend.configure(&ctx),
            Err(Error::UnsupportedCross { .. })
        ));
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
                assert_eq!(log, ctx.build_dir.join("boba-build.log"));
                assert!(fs::read_to_string(log).unwrap().starts_with("line 1\n"));
                assert!(tail.starts_with("line 5\n"));
                assert!(tail.ends_with("\nfailure"));
                assert_eq!(tail.lines().count(), 40);
            }
            result => panic!("expected command failure: {result:?}"),
        }
    }
}
