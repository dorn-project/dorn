use std::collections::BTreeMap;

use dorn_abi::{AbiProfile, CRuntime, CompilerFamily, CxxStdlib};
use dorn_core::{Env, Os};

use crate::{Error, Toolchain};

impl Toolchain {
    pub fn abi_profile(
        &self,
        build_profile: &str,
        cxx_standard: Option<&str>,
    ) -> Result<AbiProfile, Error> {
        let mut c_runtime = self.runtime.clone().ok_or(Error::UnknownRuntime)?;
        let cxx_stdlib = match self.compiler.family {
            CompilerFamily::Gcc => CxxStdlib::Libstdcxx,
            CompilerFamily::AppleClang => CxxStdlib::Libcxx,
            CompilerFamily::Msvc | CompilerFamily::ClangCl => CxxStdlib::MsvcStl,
            CompilerFamily::Clang => {
                self.cxx_stdlib
                    .unwrap_or(match (&self.target.os, &self.target.env) {
                        (Os::Macos, _) => CxxStdlib::Libcxx,
                        (Os::Windows, Env::Msvc) => CxxStdlib::MsvcStl,
                        _ => CxxStdlib::Libstdcxx,
                    })
            }
        };
        if let CRuntime::Msvcrt { debug, .. } = &mut c_runtime {
            *debug = build_profile.eq_ignore_ascii_case("debug");
        }
        let mut flags = BTreeMap::new();
        if cxx_stdlib == CxxStdlib::Libstdcxx {
            flags.insert("_GLIBCXX_USE_CXX11_ABI".into(), "1".into());
        }
        Ok(AbiProfile {
            target: self.target.clone(),
            compiler: self.compiler.clone(),
            cxx_stdlib,
            c_runtime,
            cxx_standard: cxx_standard.map(str::to_owned),
            build_profile: build_profile.to_owned(),
            flags,
        })
    }
}

#[cfg(test)]
mod tests {
    use dorn_abi::CompilerId;
    use dorn_core::Version;

    use super::*;

    #[test]
    fn derives_profiles_by_family_without_guessing_the_runtime() {
        let cases = [
            (
                CompilerFamily::Gcc,
                "x86_64-linux-gnu",
                CRuntime::Glibc {
                    min: Version::new(2, 35, 0),
                },
                CxxStdlib::Libstdcxx,
            ),
            (
                CompilerFamily::Clang,
                "aarch64-linux-musl",
                CRuntime::Musl,
                CxxStdlib::Libstdcxx,
            ),
            (
                CompilerFamily::AppleClang,
                "aarch64-macos",
                CRuntime::Darwin {
                    min_os: Version::new(14, 0, 0),
                },
                CxxStdlib::Libcxx,
            ),
            (
                CompilerFamily::Msvc,
                "x86_64-windows-msvc",
                CRuntime::Msvcrt {
                    static_link: true,
                    debug: false,
                },
                CxxStdlib::MsvcStl,
            ),
            (
                CompilerFamily::ClangCl,
                "aarch64-windows-msvc",
                CRuntime::Msvcrt {
                    static_link: false,
                    debug: false,
                },
                CxxStdlib::MsvcStl,
            ),
        ];
        for (family, target, runtime, stdlib) in cases {
            let mut toolchain = Toolchain {
                compiler: CompilerId {
                    family,
                    version: Version::new(19, 0, 0),
                },
                cc: "cc".into(),
                cxx: None,
                linker: None,
                archiver: None,
                target: target.parse().unwrap(),
                runtime: Some(runtime),
                cxx_stdlib: None,
                apple_sdk: None,
            };
            let profile = toolchain.abi_profile("Debug", Some("23")).unwrap();
            assert_eq!(profile.compiler, toolchain.compiler);
            assert_eq!(profile.target, toolchain.target);
            assert_eq!(profile.build_profile, "Debug");
            assert_eq!(profile.cxx_standard.as_deref(), Some("23"));
            assert_eq!(profile.cxx_stdlib, stdlib);
            assert_eq!(
                profile
                    .flags
                    .get("_GLIBCXX_USE_CXX11_ABI")
                    .map(String::as_str),
                (stdlib == CxxStdlib::Libstdcxx).then_some("1")
            );
            if let Some(CRuntime::Msvcrt { static_link, .. }) = toolchain.runtime {
                assert_eq!(
                    profile.c_runtime,
                    CRuntime::Msvcrt {
                        static_link,
                        debug: true
                    }
                );
                assert_eq!(
                    toolchain.abi_profile("Release", None).unwrap().c_runtime,
                    CRuntime::Msvcrt {
                        static_link,
                        debug: false
                    }
                );
            } else {
                assert_eq!(Some(profile.c_runtime), toolchain.runtime);
            }
            if family == CompilerFamily::Clang {
                toolchain.cxx_stdlib = Some(CxxStdlib::Libcxx);
                let profile = toolchain.abi_profile("release", None).unwrap();
                assert_eq!(profile.cxx_stdlib, CxxStdlib::Libcxx);
                assert!(profile.flags.is_empty());
            }
            toolchain.runtime = None;
            assert!(matches!(
                toolchain.abi_profile("release", None),
                Err(Error::UnknownRuntime)
            ));
        }
    }
}
