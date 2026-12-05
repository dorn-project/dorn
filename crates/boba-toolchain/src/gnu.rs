use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};

use boba_abi::{CRuntime, CompilerFamily, CompilerId, CxxStdlib};
use boba_core::{Arch, Env, Os, Target, Version};

use crate::{Error, ProbeEnv, Toolchain, ToolchainProbe};

pub(crate) type Runner = dyn Fn(&Path, &[&str], &ProbeEnv) -> io::Result<String>;

pub(crate) fn run(program: &Path, args: &[&str], env: &ProbeEnv) -> io::Result<String> {
    let output = Command::new(program)
        .args(args)
        .env_clear()
        .envs(&env.vars)
        .env("LC_ALL", "C")
        .env(
            "PATH",
            std::env::join_paths(&env.path_dirs).map_err(io::Error::other)?,
        )
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "{}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim(),
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn command(runner: &Runner, program: &Path, arg: &str, env: &ProbeEnv) -> Result<String, Error> {
    runner(program, &[arg], env).map_err(|source| Error::ProbeCommand {
        program: program.to_path_buf(),
        arg: arg.to_owned(),
        source,
    })
}

pub(crate) fn identify(compiler: &Path, env: &ProbeEnv) -> Result<Option<Toolchain>, Error> {
    identify_with(compiler, env, &run, &Target::host())
}

pub(crate) fn identify_with(
    compiler: &Path,
    env: &ProbeEnv,
    runner: &Runner,
    host: &Target,
) -> Result<Option<Toolchain>, Error> {
    let banner = command(runner, compiler, "--version", env)?;
    let Some(compiler_id) = compiler_id(&banner) else {
        return Ok(None);
    };
    let triple = command(runner, compiler, "-dumpmachine", env)?;
    let Some(target) = target(triple.trim()) else {
        return Ok(None);
    };
    let (driver, cxx, archive) = match compiler_id.family {
        CompilerFamily::AppleClang | CompilerFamily::Clang => ("clang", "clang++", "llvm-ar"),
        _ => ("gcc", "g++", "ar"),
    };
    let stem = compiler
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("");
    let (prefix, suffix) = stem.rsplit_once(driver).unwrap_or(("", ""));
    let sibling = |names: &[String]| {
        let dir = compiler.parent().unwrap_or(Path::new(""));
        names.iter().find_map(|name| find_at(&dir.join(name), env))
    };
    let cxx = sibling(&[format!("{prefix}{cxx}{suffix}")]);
    let mut archive_names = vec![
        format!("{prefix}{archive}{suffix}"),
        format!("{prefix}{archive}"),
    ];
    if archive != "ar" {
        archive_names.push(format!("{prefix}ar"));
    }
    let archiver = sibling(&archive_names);
    let runtime = if compiler_id.family == CompilerFamily::AppleClang && target.os == Os::Macos {
        runner(compiler, &["-dM", "-E", "-x", "c", "-"], env)
            .ok()
            .and_then(|macros| darwin_runtime(&macros))
    } else {
        runtime(compiler, &target, host, env, runner)
    };
    let cxx_stdlib = if compiler_id.family == CompilerFamily::Clang {
        env.var("CXXFLAGS")
            .into_iter()
            .flat_map(str::split_whitespace)
            .filter_map(|flag| match flag {
                "-stdlib=libc++" => Some(CxxStdlib::Libcxx),
                "-stdlib=libstdc++" => Some(CxxStdlib::Libstdcxx),
                _ => None,
            })
            .next_back()
    } else {
        None
    };
    Ok(Some(Toolchain {
        compiler: compiler_id,
        cc: compiler.to_path_buf(),
        cxx,
        linker: None,
        archiver,
        target,
        runtime,
        cxx_stdlib,
        apple_sdk: None,
    }))
}

fn darwin_runtime(macros: &str) -> Option<CRuntime> {
    let version: u64 = macros
        .lines()
        .find_map(|line| {
            line.strip_prefix("#define __ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__ ")
        })?
        .trim()
        .parse()
        .ok()?;
    Some(CRuntime::Darwin {
        min_os: Version::new(version / 10_000, version / 100 % 100, version % 100),
    })
}

fn runtime(
    compiler: &Path,
    target: &Target,
    host: &Target,
    env: &ProbeEnv,
    runner: &Runner,
) -> Option<CRuntime> {
    match (&target.os, &target.env) {
        (Os::Linux, Env::Musl) => Some(CRuntime::Musl),
        (Os::Linux, Env::Gnu) if target == host => {
            let getconf = lookup(Path::new("getconf"), env)?;
            let info = runner(&getconf, &["GNU_LIBC_VERSION"], env).ok()?;
            let version = info.trim().strip_prefix("glibc ")?;
            Some(CRuntime::Glibc {
                min: numeric_version(version)?,
            })
        }
        (Os::Linux, Env::Gnu) => {
            let macros = runner(
                compiler,
                &["-dM", "-E", "-include", "features.h", "-x", "c", "-"],
                env,
            )
            .ok()?;
            let number = |name| {
                macros
                    .lines()
                    .filter_map(|line| line.strip_prefix("#define ")?.split_once(' '))
                    .find_map(|(key, value)| {
                        (key == name).then(|| value.trim().parse().ok()).flatten()
                    })
            };
            Some(CRuntime::Glibc {
                min: Version::new(number("__GLIBC__")?, number("__GLIBC_MINOR__")?, 0),
            })
        }
        _ => None,
    }
}

fn numeric_version(token: &str) -> Option<Version> {
    let mut numbers = token.split('.');
    let major = numbers.next()?.parse().ok()?;
    let minor = numbers.next()?.parse().ok()?;
    let patch = numbers
        .next()
        .map(str::parse)
        .transpose()
        .ok()?
        .unwrap_or(0);
    (numbers.next().is_none()).then(|| Version::new(major, minor, patch))
}

fn compiler_id(banner: &str) -> Option<CompilerId> {
    let line = banner.lines().next()?;
    let clang_version = |marker| -> Option<Version> {
        let (_, tail) = line.split_once(marker)?;
        numeric_version(tail.split_whitespace().next()?.split(['-', '+']).next()?)
    };
    let (family, version) = if line.contains("Apple clang version ") {
        (
            CompilerFamily::AppleClang,
            clang_version("Apple clang version ")?,
        )
    } else if line.contains("clang version ") {
        (CompilerFamily::Clang, clang_version("clang version ")?)
    } else if line.to_ascii_lowercase().contains("gcc")
        || banner.contains("Free Software Foundation")
    {
        (
            CompilerFamily::Gcc,
            line.split_whitespace().rev().find_map(numeric_version)?,
        )
    } else {
        return None;
    };
    Some(CompilerId { family, version })
}

fn target(triple: &str) -> Option<Target> {
    let mut parts = triple.split('-');
    let arch = match parts.next()? {
        "x86_64" => Arch::X86_64,
        "aarch64" | "arm64" => Arch::Aarch64,
        _ => return None,
    };
    let parts: Vec<_> = parts.collect();
    let has = |value| parts.contains(&value);
    let (os, env) = if has("linux") && parts.iter().any(|part| part.starts_with("musl")) {
        (Os::Linux, Env::Musl)
    } else if has("linux") && has("gnu") {
        (Os::Linux, Env::Gnu)
    } else if has("apple")
        && parts
            .iter()
            .any(|part| part.starts_with("darwin") || part.starts_with("macosx"))
    {
        (Os::Macos, Env::None)
    } else if has("mingw32") || (has("windows") && (has("gnu") || has("mingw"))) {
        (Os::Windows, Env::Mingw)
    } else if has("windows") && parts.iter().any(|part| part.starts_with("msvc")) {
        (Os::Windows, Env::Msvc)
    } else {
        return None;
    };
    Some(Target { arch, os, env })
}

pub(crate) fn lookup(program: &Path, env: &ProbeEnv) -> Option<PathBuf> {
    let found = if program.components().count() == 1 && program.file_name().is_some() {
        env.path_dirs
            .iter()
            .find_map(|dir| find_at(&dir.join(program), env))
    } else {
        find_at(program, env)
    }?;
    absolute(found)
}

fn absolute(path: PathBuf) -> Option<PathBuf> {
    std::path::absolute(path).ok()
}

fn find_at(path: &Path, env: &ProbeEnv) -> Option<PathBuf> {
    if executable(path) {
        return Some(path.to_path_buf());
    }
    if cfg!(windows) && path.extension().is_none() {
        return extensions(env).find_map(|extension| {
            let mut path = path.as_os_str().to_os_string();
            path.push(extension);
            let path = PathBuf::from(path);
            executable(&path).then_some(path)
        });
    }
    None
}

fn extensions(env: &ProbeEnv) -> impl Iterator<Item = &str> {
    env.var("PATHEXT")
        .unwrap_or(".COM;.EXE;.BAT;.CMD")
        .split(';')
        .filter(|extension| {
            extension.strip_prefix('.').is_some_and(|rest| {
                !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_alphanumeric())
            })
        })
}

fn executable(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    metadata.is_file()
}

pub struct GccProbe;
pub struct ClangProbe;

impl ToolchainProbe for GccProbe {
    fn name(&self) -> &'static str {
        "gcc"
    }
    fn probe(&self, env: &ProbeEnv) -> Result<Vec<Toolchain>, Error> {
        discover(env, "gcc", CompilerFamily::Gcc, identify)
    }
}

impl ToolchainProbe for ClangProbe {
    fn name(&self) -> &'static str {
        "clang"
    }
    fn probe(&self, env: &ProbeEnv) -> Result<Vec<Toolchain>, Error> {
        discover(env, "clang", CompilerFamily::Clang, identify)
    }
}

fn discover(
    env: &ProbeEnv,
    driver: &str,
    family: CompilerFamily,
    identify: impl Fn(&Path, &ProbeEnv) -> Result<Option<Toolchain>, Error>,
) -> Result<Vec<Toolchain>, Error> {
    let candidates: BTreeSet<_> = env
        .path_dirs
        .iter()
        .flat_map(|dir| {
            fs::read_dir(dir)
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|entry| {
                    let file = entry.file_name();
                    let name = file.to_str()?;
                    let lower;
                    let name = if cfg!(windows) {
                        lower = name.to_ascii_lowercase();
                        let (stem, extension) = lower.rsplit_once('.')?;
                        if !extensions(env).any(|ext| ext[1..].eq_ignore_ascii_case(extension)) {
                            return None;
                        }
                        stem
                    } else {
                        name
                    };
                    let stem = name
                        .rsplit_once('-')
                        .filter(|(_, tail)| {
                            !tail.is_empty() && tail.bytes().all(|ch| ch.is_ascii_digit())
                        })
                        .map_or(name, |(stem, _)| stem);
                    let matched = stem == driver
                        || (family == CompilerFamily::Gcc
                            && stem.strip_suffix("-gcc").and_then(target).is_some());
                    matched
                        .then(|| absolute(entry.path()))
                        .flatten()
                        .filter(|path| executable(path))
                })
        })
        .collect();
    let mut seen = BTreeSet::new();
    let mut found = Vec::new();
    let mut first_error = None;
    for path in candidates {
        let canonical = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if !seen.insert(canonical) {
            continue;
        }
        match identify(&path, env) {
            Ok(Some(toolchain))
                if toolchain.compiler.family == family
                    || (family == CompilerFamily::Clang
                        && toolchain.compiler.family == CompilerFamily::AppleClang) =>
            {
                found.push(toolchain)
            }
            Ok(_) => {}
            Err(error) => {
                first_error.get_or_insert(error);
            }
        }
    }
    if found.is_empty() {
        if let Some(error) = first_error {
            return Err(error);
        }
    }
    Ok(found)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn executable_fixture(dir: &Path, stem: &str) -> PathBuf {
        let path = if cfg!(windows) {
            dir.join(format!("{stem}.exe"))
        } else {
            dir.join(stem)
        };
        fs::write(&path, []).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        path
    }

    #[test]
    fn identifies_gcc_and_its_matching_siblings_and_runtime() {
        let dir = tempfile::tempdir().unwrap();
        let cc = executable_fixture(dir.path(), "x86_64-linux-gnu-gcc-13");
        let cxx = executable_fixture(dir.path(), "x86_64-linux-gnu-g++-13");
        let ar = executable_fixture(dir.path(), "x86_64-linux-gnu-ar");
        let getconf = executable_fixture(dir.path(), "getconf");
        let env = ProbeEnv {
            path_dirs: vec![dir.path().into()],
            ..ProbeEnv::default()
        };
        let runner = move |program: &Path, args: &[&str], _: &ProbeEnv| match args {
            ["--version"] => Ok("x86_64-linux-gnu-gcc-13 (Debian 13.3.0-1) 13.3.0".into()),
            ["-dumpmachine"] => Ok("x86_64-linux-gnu\n".into()),
            ["GNU_LIBC_VERSION"] => {
                assert_eq!(
                    fs::canonicalize(program).unwrap(),
                    fs::canonicalize(&getconf).unwrap()
                );
                Ok("glibc 2.35\n".into())
            }
            ["-dM", "-E", "-include", "features.h", "-x", "c", "-"] => {
                assert_eq!(program.file_stem().unwrap(), "x86_64-linux-gnu-gcc-13");
                Ok("#define __GLIBC__ 2\n#define __GLIBC_MINOR__ 31\n".into())
            }
            _ => panic!("unexpected probe {args:?}"),
        };
        let native = "x86_64-linux-gnu".parse().unwrap();
        let found = identify_with(&cc, &env, &runner, &native).unwrap().unwrap();
        assert_eq!(found.cc, cc);
        for (found, expected) in [(found.cxx, cxx), (found.archiver, ar)] {
            assert_eq!(
                fs::canonicalize(found.unwrap()).unwrap(),
                fs::canonicalize(expected).unwrap()
            );
        }
        assert_eq!(found.compiler.family, CompilerFamily::Gcc);
        assert_eq!(found.compiler.version, Version::new(13, 3, 0));
        assert_eq!(
            found.runtime,
            Some(CRuntime::Glibc {
                min: Version::new(2, 35, 0)
            })
        );
        let cross = "aarch64-linux-gnu".parse().unwrap();
        assert_eq!(
            identify_with(&cc, &env, &runner, &cross)
                .unwrap()
                .unwrap()
                .runtime,
            Some(CRuntime::Glibc {
                min: Version::new(2, 31, 0)
            })
        );
    }

    #[test]
    fn recognizes_clang_variants_and_supported_targets() {
        for (triple, expected) in [
            ("arm64-apple-darwin25.1", "aarch64-macos"),
            ("arm64-apple-macosx15.0.0", "aarch64-macos"),
            ("aarch64-unknown-linux-musl", "aarch64-linux-musl"),
            ("x86_64-w64-mingw32", "x86_64-windows-mingw"),
            ("x86_64-pc-windows-msvc19.40.0", "x86_64-windows-msvc"),
        ] {
            assert_eq!(target(triple).unwrap().to_string(), expected);
        }
        assert!(target("riscv64-linux-gnu").is_none());
        assert_eq!(
            compiler_id("Apple clang version 21.0.0 (clang-2100)")
                .unwrap()
                .family,
            CompilerFamily::AppleClang
        );
        let runner = |_: &Path, args: &[&str], _: &ProbeEnv| match args {
            ["--version"] => Ok("Ubuntu clang version 19.1.0-rc1".into()),
            ["-dumpmachine"] => Ok("aarch64-unknown-linux-musl".into()),
            _ => panic!("unexpected probe {args:?}"),
        };
        let env = ProbeEnv {
            vars: [(
                "CXXFLAGS".into(),
                "-O2 -stdlib=libstdc++ -stdlib=libc++".into(),
            )]
            .into(),
            ..ProbeEnv::default()
        };
        let result = identify_with(Path::new("clang-19"), &env, &runner, &Target::host())
            .unwrap()
            .unwrap();
        assert_eq!(result.compiler.family, CompilerFamily::Clang);
        assert_eq!(result.compiler.version, Version::new(19, 1, 0));
        assert_eq!(result.runtime, Some(CRuntime::Musl));
        assert_eq!(result.cxx_stdlib, Some(CxxStdlib::Libcxx));
    }

    #[test]
    fn apple_clang_uses_the_effective_macos_minimum_not_the_darwin_kernel_version() {
        let runner = |_: &Path, args: &[&str], _: &ProbeEnv| match args {
            ["--version"] => Ok("Apple clang version 17.0.0".into()),
            ["-dumpmachine"] => Ok("arm64-apple-darwin25.1".into()),
            ["-dM", "-E", "-x", "c", "-"] => {
                Ok("#define __ENVIRONMENT_MAC_OS_X_VERSION_MIN_REQUIRED__ 150201\n".into())
            }
            _ => panic!("unexpected probe {args:?}"),
        };
        let result = identify_with(
            Path::new("clang"),
            &ProbeEnv::default(),
            &runner,
            &Target::host(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            result.runtime,
            Some(CRuntime::Darwin {
                min_os: Version::new(15, 2, 1)
            })
        );
        assert_eq!(darwin_runtime("#define __APPLE__ 1"), None);
    }

    #[test]
    fn discovers_sorted_versioned_names_and_reports_failures() {
        let dir = tempfile::tempdir().unwrap();
        let gcc = executable_fixture(dir.path(), "gcc");
        let versioned = executable_fixture(dir.path(), "gcc-13");
        let cross = executable_fixture(dir.path(), "aarch64-linux-gnu-gcc");
        let cross_versioned = executable_fixture(dir.path(), "aarch64-linux-gnu-gcc-13");
        executable_fixture(dir.path(), "unrelated-gcc");
        executable_fixture(dir.path(), "gcc-ar");
        executable_fixture(dir.path(), "clang-19");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&versioned, dir.path().join("gcc-99")).unwrap();
        let env = ProbeEnv {
            path_dirs: vec![dir.path().into(), dir.path().into()],
            ..ProbeEnv::default()
        };
        let identify = |cc: &Path, env: &ProbeEnv| {
            identify_with(
                cc,
                env,
                &|_, args, _| match args {
                    ["--version"] => Ok("gcc 13.1.0".into()),
                    ["-dumpmachine"] => Ok("aarch64-linux-gnu".into()),
                    ["-dM", "-E", "-include", "features.h", "-x", "c", "-"] => {
                        Err(io::Error::other("sysroot has no features.h"))
                    }
                    _ => panic!("unexpected probe {args:?}"),
                },
                &"x86_64-linux-gnu".parse().unwrap(),
            )
        };
        let found = discover(&env, "gcc", CompilerFamily::Gcc, identify).unwrap();
        let mut expected = [gcc, versioned, cross, cross_versioned];
        expected.sort();
        assert!(found.iter().all(|tc| tc.runtime.is_none()));
        assert_eq!(
            found.into_iter().map(|tc| tc.cc).collect::<Vec<_>>(),
            expected
        );
        assert!(
            discover(&ProbeEnv::default(), "gcc", CompilerFamily::Gcc, identify)
                .unwrap()
                .is_empty()
        );
        assert!(matches!(
            identify_with(
                Path::new("bad-cc"),
                &env,
                &|_, _, _| Err(io::Error::other("test failure")),
                &Target::host()
            ),
            Err(Error::ProbeCommand { .. })
        ));
    }

    #[cfg(windows)]
    #[test]
    fn looks_up_bare_windows_executables_using_pathext() {
        let dir = tempfile::tempdir().unwrap();
        executable_fixture(dir.path(), "clang");
        let env = ProbeEnv {
            path_dirs: vec![dir.path().into()],
            vars: [("Pathext".into(), ".EXE".into())].into(),
        };
        assert!(lookup(Path::new("clang"), &env).is_some());
        let env = ProbeEnv {
            vars: [("PATHEXT".into(), ".CMD".into())].into(),
            ..env
        };
        assert!(lookup(Path::new("clang"), &env).is_none());
    }
}
