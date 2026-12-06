//! IDE integration files for one target: consumer compiler flags and CMake toolchain/preset files.

use std::{
    fmt::Write,
    io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use dorn_abi::{CRuntime, CompilerFamily};
use dorn_core::{Digest, Os, Target};
use dorn_toolchain::{ProbeEnv, Toolchain};

use crate::{
    Error,
    cmake::{FIND_ROOT_MODES, quote, toolchain_header},
    cross_arch,
};

/// Target details a GCC-compatible compiler reports about itself.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CompilerInfo {
    pub triple: String,
    pub sysroot: Option<PathBuf>,
    pub system_includes: Vec<PathBuf>,
}

/// Queries the selected host compiler; never runs target binaries. MSVC-style compilers return `None`.
pub fn probe_compiler(
    toolchain: &Toolchain,
    env: &ProbeEnv,
) -> Result<Option<CompilerInfo>, Error> {
    if matches!(
        toolchain.compiler.family,
        CompilerFamily::Msvc | CompilerFamily::ClangCl
    ) {
        return Ok(None);
    }
    let run = |args: &[&str]| -> Result<_, Error> {
        let output = Command::new(&toolchain.cc)
            .args(args)
            .env_clear()
            .envs(&env.vars)
            .env("LC_ALL", "C")
            .env(
                "PATH",
                std::env::join_paths(&env.path_dirs).map_err(io::Error::other)?,
            )
            .stdin(Stdio::null())
            .output()
            .map_err(|error| {
                io::Error::new(error.kind(), format!("{}: {error}", toolchain.cc.display()))
            })?;
        Ok(output)
    };
    let failed = |args: &[&str], output: &std::process::Output| {
        Error::Io(io::Error::other(format!(
            "{} {} failed ({}): {}",
            toolchain.cc.display(),
            args.join(" "),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )))
    };
    let args = ["-dumpmachine"];
    let output = run(&args)?;
    if !output.status.success() {
        return Err(failed(&args, &output));
    }
    let triple = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let sysroot = match &toolchain.apple_sdk {
        Some(sdk) => Some(sdk.path.clone()),
        // Clang may not support -print-sysroot; treat failure as no explicit sysroot.
        None => Some(run(&["-print-sysroot"])?)
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
            .filter(|path| !path.is_empty())
            .map(PathBuf::from),
    };
    let args = ["-E", "-v", "-x", "c", "-"];
    let output = run(&args)?;
    if !output.status.success() {
        return Err(failed(&args, &output));
    }
    Ok(Some(CompilerInfo {
        triple,
        sysroot,
        system_includes: system_includes(&String::from_utf8_lossy(&output.stderr)),
    }))
}

/// Parses the `#include <...>` search list printed by `cc -E -v`.
pub fn system_includes(verbose: &str) -> Vec<PathBuf> {
    verbose
        .lines()
        .skip_while(|line| !line.starts_with("#include <...> search starts here:"))
        .skip(1)
        .take_while(|line| !line.starts_with("End of search list."))
        .map(str::trim)
        // shortcut: Apple framework directories are skipped; add -iframework when IDE macOS support needs them.
        .filter(|line| !line.is_empty() && !line.ends_with("(framework directory)"))
        .map(PathBuf::from)
        .collect()
}

/// `compile_flags.txt` for consumer sources: target, sysroot and system headers, then the prefix include.
pub fn compile_flags(info: Option<&CompilerInfo>, include: &Path) -> String {
    let mut text = String::new();
    if let Some(info) = info {
        writeln!(text, "--target={}", info.triple).unwrap();
        if let Some(sysroot) = &info.sysroot {
            writeln!(text, "--sysroot={}", sysroot.display()).unwrap();
        }
        for dir in &info.system_includes {
            writeln!(text, "-isystem\n{}", dir.display()).unwrap();
        }
    }
    writeln!(text, "-I\n{}", include.display()).unwrap();
    text
}

/// CMake toolchain file for consumers of `prefix`. Cross targets search only the prefix
/// (and an explicit compiler sysroot) and never configure an emulator.
pub fn cmake_toolchain(
    host: &Target,
    toolchain: &Toolchain,
    info: Option<&CompilerInfo>,
    prefix: &Path,
) -> Result<String, Error> {
    let target = &toolchain.target;
    let cross = cross_arch(host, target)?;
    let mut text = toolchain_header(toolchain, cross);
    let prefix = quote(&prefix.to_string_lossy().replace(';', "\\;"));
    let Some(arch) = cross else {
        writeln!(text, "list(APPEND CMAKE_PREFIX_PATH {prefix})").unwrap();
        return Ok(text);
    };
    if target.os == Os::Macos {
        writeln!(text, "set(CMAKE_OSX_ARCHITECTURES {arch})").unwrap();
        if let Some(CRuntime::Darwin { min_os }) = &toolchain.runtime {
            writeln!(text, "set(CMAKE_OSX_DEPLOYMENT_TARGET {min_os})").unwrap();
        }
        if let Some(sdk) = &toolchain.apple_sdk {
            writeln!(
                text,
                "set(CMAKE_OSX_SYSROOT {})",
                quote(&sdk.path.to_string_lossy())
            )
            .unwrap();
        }
    } else if let Some(sysroot) = info
        .and_then(|info| info.sysroot.as_deref())
        .filter(|path| path.parent().is_some())
    {
        // A "/" sysroot (Debian gcc-cross) would expose host libraries to ONLY-mode lookups.
        writeln!(
            text,
            "set(CMAKE_SYSROOT {})",
            quote(&sysroot.to_string_lossy())
        )
        .unwrap();
    }
    writeln!(text, "set(CMAKE_FIND_ROOT_PATH {prefix})").unwrap();
    text.push_str(FIND_ROOT_MODES);
    Ok(text)
}

fn preset_name(target: &Target) -> String {
    format!("dorn-{target}")
}

/// CMake presets (version 4, CMake 3.23+) using the `toolchain.cmake` next to this file.
pub fn cmake_presets(host: &Target, target: &Target, profile: &str, prefix: &Path) -> String {
    let name = preset_name(target);
    let mut binary_dir = format!("${{sourceDir}}/build/{name}");
    if target != host {
        // CMake caches library paths across configure runs.
        let digest = Digest::of(prefix.as_os_str().as_encoded_bytes()).hex();
        binary_dir.push('-');
        binary_dir.push_str(&digest[..12]);
    }
    let build_type = if profile.eq_ignore_ascii_case("debug") {
        "Debug"
    } else {
        "Release"
    };
    let presets = serde_json::json!({
        "version": 4,
        "configurePresets": [{
            "name": name,
            "displayName": format!("Dorn {target} ({profile})"),
            "binaryDir": binary_dir,
            "toolchainFile": "${fileDir}/toolchain.cmake",
            "cacheVariables": {
                "CMAKE_BUILD_TYPE": build_type,
                "CMAKE_EXPORT_COMPILE_COMMANDS": "ON",
            },
        }],
    });
    format!("{presets:#}\n")
}

/// Index that includes per-target preset files given relative to its directory.
pub fn cmake_preset_index(includes: &[String]) -> String {
    format!(
        "{:#}\n",
        serde_json::json!({ "version": 4, "include": includes })
    )
}

#[cfg(test)]
mod tests {
    use dorn_abi::{CompilerId, CxxStdlib};
    use dorn_core::Version;

    use super::*;

    fn gcc(target: &str) -> Toolchain {
        Toolchain {
            compiler: CompilerId {
                family: CompilerFamily::Gcc,
                version: Version::new(11, 0, 0),
            },
            cc: format!("/usr/bin/{target}-gcc").into(),
            cxx: Some(format!("/usr/bin/{target}-g++").into()),
            linker: None,
            archiver: Some(format!("/usr/bin/{target}-ar").into()),
            target: target.parse().unwrap(),
            runtime: Some(CRuntime::Glibc {
                min: Version::new(2, 35, 0),
            }),
            cxx_stdlib: Some(CxxStdlib::Libstdcxx),
            apple_sdk: None,
        }
    }

    const VERBOSE: &str = "\
Using built-in specs.
#include \"...\" search starts here:
 /quoted/only
#include <...> search starts here:
 /usr/lib/gcc-cross/aarch64-linux-gnu/11/include
 /usr/lib/gcc-cross/aarch64-linux-gnu/11/../../../../aarch64-linux-gnu/include
 /System/Library/Frameworks (framework directory)
End of search list.
 /after/end
";

    #[test]
    fn parses_angle_include_search_list() {
        assert_eq!(
            system_includes(VERBOSE),
            [
                PathBuf::from("/usr/lib/gcc-cross/aarch64-linux-gnu/11/include"),
                "/usr/lib/gcc-cross/aarch64-linux-gnu/11/../../../../aarch64-linux-gnu/include"
                    .into(),
            ]
        );
        assert!(system_includes("").is_empty());
        assert!(system_includes("#include <...> search starts here:\n").is_empty());
    }

    #[test]
    fn compile_flags_carry_target_sysroot_and_system_headers() {
        let include = Path::new("/p/.dorn/prefix/include");
        assert_eq!(
            compile_flags(None, include),
            "-I\n/p/.dorn/prefix/include\n"
        );
        let info = CompilerInfo {
            triple: "aarch64-linux-gnu".into(),
            sysroot: Some("/sysroot".into()),
            system_includes: vec!["/a".into(), "/b".into()],
        };
        assert_eq!(
            compile_flags(Some(&info), include),
            "--target=aarch64-linux-gnu\n--sysroot=/sysroot\n-isystem\n/a\n-isystem\n/b\n-I\n/p/.dorn/prefix/include\n"
        );
    }

    #[test]
    fn cross_toolchain_roots_lookup_in_prefix_without_emulator() {
        let host = "x86_64-linux-gnu".parse().unwrap();
        let prefix = Path::new("/p/.dorn/prefix");
        let mut info = CompilerInfo {
            triple: "aarch64-linux-gnu".into(),
            sysroot: Some("/".into()),
            system_includes: Vec::new(),
        };
        let cross = cmake_toolchain(&host, &gcc("aarch64-linux-gnu"), Some(&info), prefix).unwrap();
        assert_eq!(
            cross,
            concat!(
                "set(CMAKE_SYSTEM_NAME Linux)\n",
                "set(CMAKE_SYSTEM_PROCESSOR aarch64)\n",
                "set(CMAKE_C_COMPILER [[/usr/bin/aarch64-linux-gnu-gcc]])\n",
                "set(CMAKE_CXX_COMPILER [[/usr/bin/aarch64-linux-gnu-g++]])\n",
                "set(CMAKE_AR [[/usr/bin/aarch64-linux-gnu-ar]])\n",
                "set(CMAKE_FIND_ROOT_PATH [[/p/.dorn/prefix]])\n",
                "set(CMAKE_FIND_ROOT_PATH_MODE_PROGRAM NEVER)\n",
                "set(CMAKE_FIND_ROOT_PATH_MODE_LIBRARY ONLY)\n",
                "set(CMAKE_FIND_ROOT_PATH_MODE_INCLUDE ONLY)\n",
                "set(CMAKE_FIND_ROOT_PATH_MODE_PACKAGE ONLY)\n",
                "set(CMAKE_CROSSCOMPILING_EMULATOR \"\")\n",
            )
        );
        info.sysroot = Some("/opt/sysroot".into());
        let cross = cmake_toolchain(&host, &gcc("aarch64-linux-gnu"), Some(&info), prefix).unwrap();
        assert!(cross.contains("set(CMAKE_SYSROOT [[/opt/sysroot]])\n"));
        let native = cmake_toolchain(&host, &gcc("x86_64-linux-gnu"), None, prefix).unwrap();
        assert!(!native.contains("CMAKE_SYSTEM_NAME"));
        assert!(native.ends_with("list(APPEND CMAKE_PREFIX_PATH [[/p/.dorn/prefix]])\n"));
        assert!(matches!(
            cmake_toolchain(&host, &gcc("aarch64-windows-msvc"), None, prefix),
            Err(Error::UnsupportedCross { .. })
        ));
    }

    #[test]
    fn presets_reference_the_sibling_toolchain() {
        let target = "aarch64-linux-gnu".parse().unwrap();
        let prefix = Path::new("/p/.dorn/prefix");
        let presets: serde_json::Value =
            serde_json::from_str(&cmake_presets(&target, &target, "debug", prefix)).unwrap();
        let preset = &presets["configurePresets"][0];
        assert_eq!(presets["version"], 4);
        assert_eq!(preset["name"], "dorn-aarch64-linux-gnu");
        assert_eq!(preset["toolchainFile"], "${fileDir}/toolchain.cmake");
        assert_eq!(
            preset["binaryDir"],
            "${sourceDir}/build/dorn-aarch64-linux-gnu"
        );
        assert_eq!(preset["cacheVariables"]["CMAKE_BUILD_TYPE"], "Debug");
        assert_eq!(
            cmake_preset_index(&[]),
            "{\n  \"include\": [],\n  \"version\": 4\n}\n"
        );
    }

    #[test]
    fn cross_preset_binary_dir_changes_with_the_install_prefix() {
        let host = "x86_64-linux-gnu".parse().unwrap();
        let target = "aarch64-linux-gnu".parse().unwrap();
        let dir = |prefix| {
            let presets: serde_json::Value =
                serde_json::from_str(&cmake_presets(&host, &target, "release", prefix)).unwrap();
            presets["configurePresets"][0]["binaryDir"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let prefix = Path::new("/p/.dorn/targets/aarch64-linux-gnu/prefix");
        let binary_dir = dir(prefix);
        assert!(binary_dir.starts_with("${sourceDir}/build/dorn-aarch64-linux-gnu-"));
        assert_eq!(binary_dir, dir(prefix));
        assert_ne!(binary_dir, dir(Path::new("/p/.dorn/prefix")));
    }

    #[cfg(unix)]
    #[test]
    fn probes_a_gcc_compatible_compiler() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let cc = dir.path().join("aarch64-linux-gnu-gcc");
        let write_compiler = |script: &str| {
            let staged = cc.with_extension("tmp");
            std::fs::write(&staged, script).unwrap();
            std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::rename(staged, &cc).unwrap();
        };
        write_compiler(&format!(
            "#!/bin/sh\ncase \"$1\" in\n-dumpmachine) echo aarch64-linux-gnu ;;\n-print-sysroot) echo / ;;\n-E) printf '%s' '{VERBOSE}' >&2 ;;\n*) exit 1 ;;\nesac\n"
        ));
        let probe = |toolchain: &Toolchain, env: &ProbeEnv| {
            for _ in 0..10 {
                match probe_compiler(toolchain, env) {
                    // Another test's fork can briefly retain the staged file's write descriptor.
                    Err(Error::Io(err)) if err.kind() == io::ErrorKind::ExecutableFileBusy => {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    result => return result,
                }
            }
            probe_compiler(toolchain, env)
        };
        let mut toolchain = gcc("aarch64-linux-gnu");
        toolchain.cc = cc.clone();
        let env = ProbeEnv::default();
        let info = probe(&toolchain, &env).unwrap().unwrap();
        assert_eq!(info.triple, "aarch64-linux-gnu");
        assert_eq!(info.sysroot, Some("/".into()));
        assert_eq!(info.system_includes.len(), 2);
        write_compiler("#!/bin/sh\nexit 3\n");
        assert!(matches!(
            probe(&toolchain, &env),
            Err(Error::Io(err)) if err.to_string().contains("-dumpmachine failed")
        ));
        toolchain.compiler.family = CompilerFamily::Msvc;
        assert_eq!(probe_compiler(&toolchain, &env).unwrap(), None);
    }
}
