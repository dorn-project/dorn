use std::path::PathBuf;

use boba_core::Version;

use crate::{Error, ProbeEnv, Toolchain, ToolchainProbe};

#[cfg(any(test, target_os = "macos"))]
use std::{path::Path, process::Command};

#[cfg(any(test, target_os = "macos"))]
use boba_abi::{CRuntime, CompilerFamily, CompilerId, CxxStdlib};
#[cfg(any(test, target_os = "macos"))]
use boba_core::{Arch, Env, Os, Target};

#[cfg(any(test, target_os = "macos"))]
const DEPLOYMENT_TARGET: &str = "MACOSX_DEPLOYMENT_TARGET";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AppleSdk {
    pub path: PathBuf,
    pub version: Version,
    pub deployment_target: Version,
    pub libtool: Option<PathBuf>,
}

pub struct AppleProbe;

impl ToolchainProbe for AppleProbe {
    fn name(&self) -> &'static str {
        "apple (xcrun)"
    }

    fn probe(&self, env: &ProbeEnv) -> Result<Vec<Toolchain>, Error> {
        #[cfg(target_os = "macos")]
        {
            let Some(xcrun) = env
                .path_dirs
                .iter()
                .map(|dir| dir.join("xcrun"))
                .find(|path| path.is_file())
            else {
                return Ok(vec![]);
            };
            let path = std::env::join_paths(&env.path_dirs)
                .map_err(|_| Error::Apple("invalid probe PATH"))?;
            discover(env, &xcrun, |command| {
                let output = command
                    .env_clear()
                    .envs(&env.vars)
                    .env("PATH", &path)
                    .output()
                    .ok()?;
                if !output.status.success() {
                    return None;
                }
                String::from_utf8(output.stdout).ok()
            })
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = env;
            Ok(vec![])
        }
    }
}

#[cfg(any(test, target_os = "macos"))]
fn discover(
    env: &ProbeEnv,
    xcrun: &Path,
    run: impl Fn(&mut Command) -> Option<String>,
) -> Result<Vec<Toolchain>, Error> {
    let sdk = |args: &[&str]| {
        run(Command::new(xcrun).args(["--sdk", "macosx"]).args(args))
            .map(|output| output.trim().to_owned())
            .filter(|output| !output.is_empty())
    };
    let find = |tool| sdk(&["--find", tool]).map(PathBuf::from);
    let Some(cc) = find("clang") else {
        return Ok(vec![]);
    };
    let Some(banner) = run(Command::new(&cc).arg("--version")) else {
        return Ok(vec![]);
    };
    let Some(apple_version) = banner
        .lines()
        .find_map(|line| line.strip_prefix("Apple clang version "))
    else {
        return Ok(vec![]);
    };
    let version = apple_version
        .split_whitespace()
        .next()
        .and_then(|value| value.parse().ok())
        .ok_or(Error::Apple("invalid Apple clang version"))?;
    let default_arch = banner
        .lines()
        .find_map(|line| line.strip_prefix("Target: "))
        .and_then(|target| target.split('-').next())
        .and_then(apple_arch);

    let sdk_path = sdk(&["--show-sdk-path"])
        .map(PathBuf::from)
        .ok_or(Error::Apple("missing macOS SDK path"))?;
    let sdk_version = sdk(&["--show-sdk-version"])
        .and_then(|value| macos_version(&value))
        .ok_or(Error::Apple("missing or invalid macOS SDK version"))?;
    let settings = sdk_path.join("SDKSettings.plist");
    let setting = |key| {
        run(Command::new("/usr/libexec/PlistBuddy")
            .args(["-c", key])
            .arg(&settings))
    };
    let sdk_archs = setting("Print :SupportedTargets:macosx:Archs")
        .ok_or(Error::Apple("missing macOS SDK architectures"))?;
    let mut archs = [Arch::Aarch64, Arch::X86_64]
        .into_iter()
        .filter(|arch| sdk_archs.lines().filter_map(apple_arch).any(|a| &a == arch))
        .collect::<Vec<_>>();
    if archs.is_empty() {
        return Err(Error::Apple("no supported macOS SDK architectures"));
    }
    archs.sort_by_key(|arch| default_arch.as_ref() != Some(arch));

    let override_target = env
        .vars
        .get(DEPLOYMENT_TARGET)
        .filter(|value| !value.trim().is_empty());
    let deployment_target = match override_target {
        Some(value) => macos_version(value),
        None => setting("Print :DefaultDeploymentTarget").and_then(|value| macos_version(&value)),
    }
    .ok_or(Error::Apple("missing or invalid macOS deployment target"))?;
    let cxx = find("clang++");
    let linker = find("ld");
    let archiver = find("ar");
    let apple_sdk = AppleSdk {
        path: sdk_path,
        version: sdk_version,
        deployment_target,
        libtool: find("libtool"),
    };
    let compiler = CompilerId {
        family: CompilerFamily::AppleClang,
        version,
    };
    Ok(archs
        .into_iter()
        .map(|arch| {
            let mut sdk = apple_sdk.clone();
            if arch == Arch::Aarch64 {
                sdk.deployment_target = sdk.deployment_target.max(Version::new(11, 0, 0));
            }
            Toolchain {
                compiler: compiler.clone(),
                cc: cc.clone(),
                cxx: cxx.clone(),
                linker: linker.clone(),
                archiver: archiver.clone(),
                target: Target {
                    arch,
                    os: Os::Macos,
                    env: Env::None,
                },
                runtime: Some(CRuntime::Darwin {
                    min_os: sdk.deployment_target.clone(),
                }),
                cxx_stdlib: Some(CxxStdlib::Libcxx),
                apple_sdk: Some(sdk),
            }
        })
        .collect())
}

#[cfg(any(test, target_os = "macos"))]
fn apple_arch(arch: &str) -> Option<Arch> {
    match arch.trim() {
        "arm64" => Some(Arch::Aarch64),
        "x86_64" => Some(Arch::X86_64),
        _ => None,
    }
}

#[cfg(any(test, target_os = "macos"))]
fn macos_version(value: &str) -> Option<Version> {
    let mut parts = value.trim().split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    parts
        .next()
        .is_none()
        .then(|| Version::new(major, minor, patch))
}

#[cfg(test)]
mod tests {
    use super::*;

    const XCRUN: &str = "/bin/xcrun";
    const CLANG: &str = "/toolchain/bin/clang";
    const SDK: &str = "/SDKs/MacOSX26.5.sdk";

    fn canned(command: &mut Command, archs: &str) -> Option<String> {
        let args = command
            .get_args()
            .map(|arg| arg.to_str().unwrap())
            .collect::<Vec<_>>();
        let program = command.get_program().to_str().unwrap();
        match (program, args.as_slice()) {
            (XCRUN, ["--sdk", "macosx", "--find", tool]) => {
                Some(format!("/toolchain/bin/{tool}\n"))
            }
            (XCRUN, ["--sdk", "macosx", "--show-sdk-path"]) => Some(format!("{SDK}\n")),
            (XCRUN, ["--sdk", "macosx", "--show-sdk-version"]) => Some("26.5\n".into()),
            (CLANG, ["--version"]) => Some(
                "Apple clang version 21.0.0 (clang-2100.1.1.101)\nTarget: x86_64-apple-darwin25.6.0\n"
                    .into(),
            ),
            ("/usr/libexec/PlistBuddy", ["-c", key, settings]) => {
                assert_eq!(Path::new(settings), Path::new(SDK).join("SDKSettings.plist"));
                match *key {
                    "Print :SupportedTargets:macosx:Archs" => Some(archs.into()),
                    "Print :DefaultDeploymentTarget" => Some("26.0\n".into()),
                    _ => panic!("unexpected SDK setting: {key}"),
                }
            }
            _ => panic!("unexpected command: {command:?}"),
        }
    }

    #[test]
    fn discovers_universal_sdk_and_default_deployment_target() {
        let found = discover(&ProbeEnv::default(), Path::new(XCRUN), |cmd| {
            canned(
                cmd,
                "Array {\n    arm64\n    x86_64h\n    x86_64\n    arm64e\n}\n",
            )
        })
        .unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].target.to_string(), "x86_64-macos");
        assert_eq!(found[1].target.to_string(), "aarch64-macos");
        for candidate in found {
            assert_eq!(candidate.compiler.family, CompilerFamily::AppleClang);
            assert_eq!(candidate.compiler.version, Version::new(21, 0, 0));
            assert_eq!(candidate.cxx_stdlib, Some(CxxStdlib::Libcxx));
            assert_eq!(candidate.cc, Path::new(CLANG));
            assert_eq!(
                candidate.cxx.as_deref(),
                Some(Path::new("/toolchain/bin/clang++"))
            );
            assert_eq!(
                candidate.linker.as_deref(),
                Some(Path::new("/toolchain/bin/ld"))
            );
            assert_eq!(
                candidate.archiver.as_deref(),
                Some(Path::new("/toolchain/bin/ar"))
            );
            assert_eq!(
                candidate.apple_sdk,
                Some(AppleSdk {
                    path: SDK.into(),
                    version: Version::new(26, 5, 0),
                    deployment_target: Version::new(26, 0, 0),
                    libtool: Some("/toolchain/bin/libtool".into()),
                })
            );
        }
    }

    #[test]
    fn limits_candidates_to_sdk_archs_and_honors_deployment_override() {
        let mut env = ProbeEnv::default();
        env.vars.insert(DEPLOYMENT_TARGET.into(), "14.2.1".into());
        let probe = |cmd: &mut Command| {
            assert!(
                !cmd.get_args()
                    .any(|arg| arg == "Print :DefaultDeploymentTarget")
            );
            canned(cmd, "Array {\n    arm64\n}\n")
        };
        let found = discover(&env, Path::new(XCRUN), probe).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].target.to_string(), "aarch64-macos");
        assert_eq!(
            found[0].apple_sdk.as_ref().unwrap().deployment_target,
            Version::new(14, 2, 1)
        );
        assert_eq!(
            found[0].abi_profile("release", None).unwrap().c_runtime,
            CRuntime::Darwin {
                min_os: Version::new(14, 2, 1),
            }
        );
        env.vars.insert(DEPLOYMENT_TARGET.into(), "invalid".into());
        assert!(matches!(
            discover(&env, Path::new(XCRUN), probe),
            Err(Error::Apple("missing or invalid macOS deployment target"))
        ));
    }

    #[test]
    fn falls_back_to_sdk_default_for_blank_deployment_override() {
        for value in ["", " \t "] {
            let mut env = ProbeEnv::default();
            env.vars.insert(DEPLOYMENT_TARGET.into(), value.into());
            let found = discover(&env, Path::new(XCRUN), |cmd| {
                canned(cmd, "Array {\n    arm64\n}\n")
            })
            .unwrap();
            assert_eq!(
                found[0].apple_sdk.as_ref().unwrap().deployment_target,
                Version::new(26, 0, 0)
            );
        }
    }

    #[test]
    fn clamps_deployment_target_only_for_arm64() {
        let mut env = ProbeEnv::default();
        env.vars.insert(DEPLOYMENT_TARGET.into(), "10.15".into());
        let found = discover(&env, Path::new(XCRUN), |cmd| {
            canned(cmd, "Array {\n    arm64\n    x86_64\n}\n")
        })
        .unwrap();
        assert_eq!(found.len(), 2);
        for (candidate, (arch, min_os)) in found.iter().zip([
            (Arch::X86_64, Version::new(10, 15, 0)),
            (Arch::Aarch64, Version::new(11, 0, 0)),
        ]) {
            assert_eq!(candidate.target.arch, arch);
            assert_eq!(
                candidate.apple_sdk.as_ref().unwrap().deployment_target,
                min_os
            );
            assert_eq!(
                candidate.abi_profile("release", None).unwrap().c_runtime,
                CRuntime::Darwin { min_os }
            );
        }
    }

    #[test]
    fn returns_no_candidates_when_clang_is_missing() {
        let env = ProbeEnv::default();
        assert!(AppleProbe.probe(&env).unwrap().is_empty());
        let found = discover(&env, Path::new(XCRUN), |cmd| {
            assert_eq!(cmd.get_program(), XCRUN);
            assert!(cmd.get_args().any(|arg| arg == "clang"));
            None
        })
        .unwrap();
        assert!(found.is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn discovers_native_apple_clang_and_macos_sdk() {
        let mut env = ProbeEnv::from_process();
        env.vars.remove(DEPLOYMENT_TARGET);
        let found = AppleProbe.probe(&env).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].target, Target::host());
        assert_ne!(found[0].target.arch, found[1].target.arch);
        for candidate in &found {
            let sdk = candidate.apple_sdk.as_ref().unwrap();
            println!(
                "{}: Apple clang {}, CC {}, SDK {} ({}), deployment target {}",
                candidate.target,
                candidate.compiler.version,
                candidate.cc.display(),
                sdk.path.display(),
                sdk.version,
                sdk.deployment_target,
            );
            assert_eq!(candidate.compiler.family, CompilerFamily::AppleClang);
            assert!(sdk.path.is_dir());
            for path in [
                Some(candidate.cc.as_path()),
                candidate.cxx.as_deref(),
                candidate.linker.as_deref(),
                candidate.archiver.as_deref(),
                sdk.libtool.as_deref(),
            ] {
                assert!(path.unwrap().is_file());
            }
        }
    }
}
