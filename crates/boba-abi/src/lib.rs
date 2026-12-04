//! Defines ABI metadata, compatibility, and fingerprints. Does not probe compilers or run builds.

use std::collections::BTreeMap;

use boba_core::{Arch, Digest, Env, Os, Target, Version};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("unimplemented: {0}")]
    Unimplemented(&'static str),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AbiProfile {
    pub target: Target,
    pub compiler: CompilerId,
    pub cxx_stdlib: CxxStdlib,
    pub c_runtime: CRuntime,
    pub cxx_standard: Option<String>,
    pub build_profile: String,
    pub flags: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CompilerId {
    pub family: CompilerFamily,
    pub version: Version,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CompilerFamily {
    Gcc,
    Clang,
    AppleClang,
    Msvc,
    ClangCl,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CxxStdlib {
    Libstdcxx,
    Libcxx,
    MsvcStl,
    None,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CRuntime {
    Glibc { min: Version },
    Musl,
    Msvcrt { static_link: bool, debug: bool },
    Darwin { min_os: Version },
    Other(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Compatibility {
    Compatible,
    Incompatible { field: &'static str, reason: String },
}

impl AbiProfile {
    pub fn fingerprint(&self) -> Digest {
        let mut text = String::from("abi-v1\n");
        let mut line = |key: &str, value: &str| {
            text.push_str(key);
            text.push('=');
            text.extend(value.escape_default());
            text.push('\n');
        };
        let (arch, arch_other) = match &self.target.arch {
            Arch::X86_64 => ("x86_64", None),
            Arch::Aarch64 => ("aarch64", None),
            Arch::Other(value) => ("other", Some(value)),
        };
        line("target.arch", arch);
        if let Some(value) = arch_other {
            line("target.arch.other", value);
        }
        let (os, os_other) = match &self.target.os {
            Os::Linux => ("linux", None),
            Os::Windows => ("windows", None),
            Os::Macos => ("macos", None),
            Os::Other(value) => ("other", Some(value)),
        };
        line("target.os", os);
        if let Some(value) = os_other {
            line("target.os.other", value);
        }
        let (env, env_other) = match &self.target.env {
            Env::Gnu => ("gnu", None),
            Env::Musl => ("musl", None),
            Env::Msvc => ("msvc", None),
            Env::Mingw => ("mingw", None),
            Env::None => ("none", None),
            Env::Other(value) => ("other", Some(value)),
        };
        line("target.env", env);
        if let Some(value) = env_other {
            line("target.env.other", value);
        }
        line(
            "compiler.family",
            match self.compiler.family {
                CompilerFamily::Gcc => "gcc",
                CompilerFamily::Clang => "clang",
                CompilerFamily::AppleClang => "apple-clang",
                CompilerFamily::Msvc => "msvc",
                CompilerFamily::ClangCl => "clang-cl",
            },
        );
        line("compiler.version", &self.compiler.version.to_string());
        line(
            "cxx-stdlib",
            match self.cxx_stdlib {
                CxxStdlib::Libstdcxx => "libstdcxx",
                CxxStdlib::Libcxx => "libcxx",
                CxxStdlib::MsvcStl => "msvc-stl",
                CxxStdlib::None => "none",
            },
        );
        match &self.c_runtime {
            CRuntime::Glibc { min } => {
                line("c-runtime", "glibc");
                line("c-runtime.min", &min.to_string());
            }
            CRuntime::Musl => line("c-runtime", "musl"),
            CRuntime::Msvcrt { static_link, debug } => {
                line("c-runtime", "msvcrt");
                line("c-runtime.static-link", &static_link.to_string());
                line("c-runtime.debug", &debug.to_string());
            }
            CRuntime::Darwin { min_os } => {
                line("c-runtime", "darwin");
                line("c-runtime.min-os", &min_os.to_string());
            }
            CRuntime::Other(value) => {
                line("c-runtime", "other");
                line("c-runtime.other", value);
            }
        }
        if let Some(standard) = &self.cxx_standard {
            line("cxx-standard", standard);
        }
        line("build-profile", &self.build_profile);
        for (key, value) in &self.flags {
            line("flag.key", key);
            line("flag.value", value);
        }
        Digest::of(text.as_bytes())
    }

    /// Version 1 requires exact equality; directional checks (e.g. minimum glibc) are deferred.
    pub fn check(&self, provided: &Self) -> Compatibility {
        let mismatches = [
            ("target", self.target != provided.target),
            ("compiler", self.compiler != provided.compiler),
            ("cxx_stdlib", self.cxx_stdlib != provided.cxx_stdlib),
            ("c_runtime", self.c_runtime != provided.c_runtime),
            ("cxx_standard", self.cxx_standard != provided.cxx_standard),
            (
                "build_profile",
                self.build_profile != provided.build_profile,
            ),
            ("flags", self.flags != provided.flags),
        ];
        match mismatches.into_iter().find(|(_, differs)| *differs) {
            Some((field, _)) => Compatibility::Incompatible {
                field,
                reason: format!("provided {field} differs from the required {field}"),
            },
            None => Compatibility::Compatible,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile() -> AbiProfile {
        AbiProfile {
            target: "x86_64-linux-gnu".parse().unwrap(),
            compiler: CompilerId {
                family: CompilerFamily::Gcc,
                version: Version::new(14, 2, 0),
            },
            cxx_stdlib: CxxStdlib::Libstdcxx,
            c_runtime: CRuntime::Glibc {
                min: Version::new(2, 17, 0),
            },
            cxx_standard: None,
            build_profile: "release".into(),
            flags: BTreeMap::new(),
        }
    }

    #[test]
    fn exact_compatibility_and_fingerprint() {
        let original = profile();
        assert_eq!(original.check(&profile()), Compatibility::Compatible);
        assert_eq!(
            original.fingerprint(),
            Digest::of(
                concat!(
                    "abi-v1\n",
                    "target.arch=x86_64\n",
                    "target.os=linux\n",
                    "target.env=gnu\n",
                    "compiler.family=gcc\n",
                    "compiler.version=14.2.0\n",
                    "cxx-stdlib=libstdcxx\n",
                    "c-runtime=glibc\n",
                    "c-runtime.min=2.17.0\n",
                    "build-profile=release\n",
                )
                .as_bytes()
            )
        );
        type Mutation = (&'static str, fn(&mut AbiProfile));
        let mutations: [Mutation; 8] = [
            ("target", |p| p.target.arch = Arch::Aarch64),
            ("compiler", |p| p.compiler.family = CompilerFamily::Clang),
            ("compiler", |p| p.compiler.version.patch += 1),
            ("cxx_stdlib", |p| p.cxx_stdlib = CxxStdlib::None),
            ("c_runtime", |p| {
                p.c_runtime = CRuntime::Glibc {
                    min: Version::new(2, 28, 0),
                }
            }),
            ("cxx_standard", |p| p.cxx_standard = Some(String::new())),
            ("build_profile", |p| p.build_profile = "debug".into()),
            ("flags", |p| {
                p.flags.insert("exceptions".into(), "off".into());
            }),
        ];
        for (field, mutate) in mutations {
            let mut changed = original.clone();
            mutate(&mut changed);
            assert_ne!(original.fingerprint(), changed.fingerprint(), "{field}");
            assert!(
                matches!(original.check(&changed), Compatibility::Incompatible { field: actual, .. } if actual == field)
            );
        }
    }
}
