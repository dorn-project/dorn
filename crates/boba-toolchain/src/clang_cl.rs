use crate::{Error, ProbeEnv, Toolchain, ToolchainProbe};

const NAME: &str = "clang-cl";

pub struct ClangClProbe;

impl ToolchainProbe for ClangClProbe {
    fn name(&self) -> &'static str {
        NAME
    }

    #[cfg(windows)]
    fn probe(&self, env: &ProbeEnv) -> Result<Vec<Toolchain>, Error> {
        discovery::discover(env, |exe, args| crate::msvc::run(NAME, exe, args))
    }

    #[cfg(not(windows))]
    fn probe(&self, _env: &ProbeEnv) -> Result<Vec<Toolchain>, Error> {
        Ok(Vec::new())
    }
}

#[cfg(any(windows, test))]
mod discovery {
    use std::{collections::BTreeSet, path::Path};

    use boba_abi::{CRuntime, CompilerFamily, CompilerId};
    use boba_core::{Arch, Env, Os, Target, Version};

    use super::*;
    use crate::msvc::env_path;

    pub(super) fn discover(
        env: &ProbeEnv,
        run: impl Fn(&Path, &[&str]) -> Result<String, Error>,
    ) -> Result<Vec<Toolchain>, Error> {
        let standalone = env_path(env, "ProgramFiles").map(|root| root.join("LLVM").join("bin"));
        let dirs = env.path_dirs.iter().chain(standalone.iter());
        let mut seen = BTreeSet::new();
        let mut candidates = Vec::new();
        for dir in dirs {
            let cc = dir.join("clang-cl.exe");
            if !cc.is_file() {
                continue;
            }
            let canonical = cc.canonicalize().map_err(|err| Error::Probe {
                probe: NAME,
                message: format!("{}: {err}", cc.display()),
            })?;
            if !seen.insert(canonical) {
                continue;
            }
            let output = run(&cc, &["--version"])?;
            let invalid = || Error::Probe {
                probe: NAME,
                message: format!("{}: missing or invalid version or target", cc.display()),
            };
            let triple = output
                .lines()
                .find_map(|line| line.strip_prefix("Target: "))
                .map(str::trim)
                .filter(|triple| triple.contains('-') && !triple.split('-').any(str::is_empty))
                .ok_or_else(invalid)?;
            let Some(target) = supported_target(triple) else {
                continue;
            };
            let version = clang_version(&output).ok_or_else(invalid)?;
            let sibling = |name| {
                let path = dir.join(name);
                path.is_file().then_some(path)
            };
            candidates.push(Toolchain {
                compiler: CompilerId {
                    family: CompilerFamily::ClangCl,
                    version,
                },
                cxx: Some(cc.clone()),
                cc,
                linker: sibling("lld-link.exe"),
                archiver: sibling("llvm-lib.exe"),
                target,
                runtime: Some(CRuntime::Msvcrt {
                    static_link: false,
                    debug: false,
                }),
                cxx_stdlib: None,
                apple_sdk: None,
            });
        }
        Ok(candidates)
    }

    fn clang_version(output: &str) -> Option<Version> {
        output.lines().find_map(|line| {
            let (_, version) = line.split_once("clang version ")?;
            version.split_whitespace().next()?.parse().ok()
        })
    }

    fn supported_target(triple: &str) -> Option<Target> {
        let parts: Vec<_> = triple.split('-').collect();
        let arch = match parts.as_slice() {
            [arch, "windows", env] | [arch, _, "windows", env]
                if env.trim_end_matches(|ch: char| ch.is_ascii_digit() || ch == '.') == "msvc" =>
            {
                *arch
            }
            _ => return None,
        };
        Some(Target {
            arch: match arch {
                "x86_64" => Arch::X86_64,
                "aarch64" => Arch::Aarch64,
                _ => return None,
            },
            os: Os::Windows,
            env: Env::Msvc,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use boba_core::Version;

    use super::*;

    #[test]
    fn finds_deduplicates_and_filters_clang_cl_candidates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Path LLVM");
        let unsupported = dir.path().join("GNU LLVM");
        let standalone = dir.path().join("LLVM/bin");
        for bin in [&path, &unsupported, &standalone] {
            fs::create_dir_all(bin).unwrap();
            fs::write(bin.join("clang-cl.exe"), "").unwrap();
        }
        fs::write(path.join("lld-link.exe"), "").unwrap();
        fs::write(path.join("llvm-lib.exe"), "").unwrap();
        let env = ProbeEnv {
            path_dirs: vec![path.clone(), path.join("."), unsupported.clone()],
            vars: [("PROGRAMFILES".into(), dir.path().to_str().unwrap().into())].into(),
        };
        let calls = std::cell::Cell::new(0);
        let candidates = discovery::discover(&env, |exe, args| {
            calls.set(calls.get() + 1);
            assert_eq!(args, ["--version"]);
            Ok(if exe.starts_with(&path) {
                "clang version 23.1.3 (https://github.com/llvm/llvm-project 0d261d1)\r\nTarget: x86_64-pc-windows-msvc\r\n"
            } else if exe.starts_with(&unsupported) {
                "clang version 19.1.0\nTarget: x86_64-w64-windows-gnu\n"
            } else {
                "Vendor LLVM clang version 19.1.0 (vendor build)\nTarget: aarch64-vendor-windows-msvc\n"
            }
            .into())
        })
        .unwrap();
        assert_eq!(calls.get(), 3);
        assert_eq!(candidates.len(), 2);
        assert_eq!(candidates[0].cc, path.join("clang-cl.exe"));
        assert_eq!(candidates[0].linker, Some(path.join("lld-link.exe")));
        assert_eq!(candidates[0].archiver, Some(path.join("llvm-lib.exe")));
        assert_eq!(candidates[0].compiler.version, Version::new(23, 1, 3));
        assert_eq!(candidates[0].target.to_string(), "x86_64-windows-msvc");
        assert_eq!(
            candidates[0].abi_profile("debug", None).unwrap().c_runtime,
            boba_abi::CRuntime::Msvcrt {
                static_link: false,
                debug: true,
            }
        );
        assert_eq!(candidates[1].cc, standalone.join("clang-cl.exe"));
        assert_eq!(candidates[1].target.to_string(), "aarch64-windows-msvc");
        assert_eq!(candidates[1].linker, None);
        assert_eq!(candidates[1].archiver, None);
    }

    #[test]
    fn skips_unsupported_targets_before_discovering_supported_clang_cl() {
        let dir = tempfile::tempdir().unwrap();
        let triples = [
            "i686-pc-windows-msvc",
            "arm64-apple-darwin24.0.0",
            "x86_64-pc-windows-msvc",
        ];
        let env = ProbeEnv {
            path_dirs: triples.map(|triple| dir.path().join(triple)).into(),
            ..ProbeEnv::default()
        };
        for bin in &env.path_dirs {
            fs::create_dir_all(bin).unwrap();
            fs::write(bin.join("clang-cl.exe"), "").unwrap();
        }
        let candidates = discovery::discover(&env, |exe, _| {
            let triple = exe.parent().unwrap().file_name().unwrap().to_str().unwrap();
            Ok(format!("clang version 19.1.0\nTarget: {triple}"))
        })
        .unwrap();
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].cc, env.path_dirs[2].join("clang-cl.exe"));
        assert_eq!(candidates[0].target.to_string(), "x86_64-windows-msvc");
    }

    #[test]
    fn normalizes_versioned_msvc_target_from_clang_cl_banner() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("clang-cl.exe");
        fs::write(&exe, "").unwrap();
        let env = ProbeEnv {
            path_dirs: vec![dir.path().into()],
            ..ProbeEnv::default()
        };
        let candidates = discovery::discover(&env, |_, _| {
            Ok("clang version 19.1.0\nTarget: x86_64-pc-windows-msvc19.40.0\n".into())
        })
        .unwrap();
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].cc, exe);
        assert_eq!(candidates[0].target.to_string(), "x86_64-windows-msvc");
    }

    #[test]
    fn handles_missing_clang_cl_and_garbage_version_output() {
        assert!(
            discovery::discover(&ProbeEnv::default(), |_, _| unreachable!())
                .unwrap()
                .is_empty()
        );
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("clang-cl.exe"), "").unwrap();
        let env = ProbeEnv {
            path_dirs: vec![dir.path().into()],
            ..ProbeEnv::default()
        };
        assert!(matches!(
            discovery::discover(&env, |_, _| Ok(
                "clang version 19.1.0\nTarget: garbage".into()
            )),
            Err(Error::Probe { probe: NAME, .. })
        ));
    }

    #[cfg(windows)]
    #[test]
    fn native_clang_cl_compiles_with_msvc_environment() {
        use boba_core::Target;

        let env = ProbeEnv::from_process();
        let candidates = ClangClProbe.probe(&env).unwrap();
        let standalone = crate::msvc::env_path(&env, "ProgramFiles")
            .map(|root| root.join("LLVM/bin/clang-cl.exe"))
            .filter(|exe| exe.is_file());
        let Some(standalone) = standalone else {
            return;
        };
        let standalone = standalone.canonicalize().unwrap();
        let clang = candidates
            .iter()
            .find(|candidate| candidate.cc.canonicalize().unwrap() == standalone)
            .expect("standalone LLVM clang-cl should be discovered");
        let host = Target::host();
        let installations = crate::msvc_installations(&env, &host).unwrap();
        let msvc = installations
            .iter()
            .find(|installation| installation.toolchain.target == clang.target)
            .expect("MSVC must provide an environment for clang-cl's target");
        crate::msvc::tests::compile_hello(clang, &msvc.environment, clang.target.arch != host.arch);
    }
}
