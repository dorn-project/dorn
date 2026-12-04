//! Discovers toolchains and derives ABI profiles. Does not select a toolchain or build packages.

mod abi;
mod apple;
mod env;
mod gnu;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use boba_abi::{CRuntime, CompilerId, CxxStdlib};
use boba_core::Target;

pub use apple::{AppleProbe, AppleSdk, macos_version};
pub use env::EnvProbe;
pub use gnu::{ClangProbe, GccProbe};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("compiler {0:?} not found")]
    CompilerNotFound(String),
    #[error("probe failed: {program:?} {arg}: {source}")]
    ProbeCommand {
        program: PathBuf,
        arg: String,
        source: std::io::Error,
    },
    #[error("toolchain C runtime is unknown")]
    UnknownRuntime,
    #[error("unimplemented: {0}")]
    Unimplemented(&'static str),
    #[error("Apple clang probe: {0}")]
    Apple(&'static str),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Toolchain {
    pub compiler: CompilerId,
    pub cc: PathBuf,
    pub cxx: Option<PathBuf>,
    pub linker: Option<PathBuf>,
    pub archiver: Option<PathBuf>,
    pub target: Target,
    pub runtime: Option<CRuntime>,
    pub cxx_stdlib: Option<CxxStdlib>,
    pub apple_sdk: Option<AppleSdk>,
}

#[derive(Clone, Debug, Default)]
pub struct ProbeEnv {
    pub path_dirs: Vec<PathBuf>,
    pub vars: BTreeMap<String, String>,
}

impl ProbeEnv {
    pub fn from_process() -> Self {
        let path_dirs = std::env::var_os("PATH")
            .map(|path| std::env::split_paths(&path).collect())
            .unwrap_or_default();
        let vars = std::env::vars_os()
            .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)))
            .collect();
        Self { path_dirs, vars }
    }

    pub fn find_program(&self, program: &Path) -> Option<PathBuf> {
        gnu::lookup(program, self)
    }

    pub(crate) fn var(&self, key: &str) -> Option<&str> {
        self.vars
            .get(key)
            .or_else(|| {
                if cfg!(windows) {
                    self.vars
                        .iter()
                        .find(|(name, _)| name.eq_ignore_ascii_case(key))
                        .map(|(_, value)| value)
                } else {
                    None
                }
            })
            .map(String::as_str)
    }
}

pub trait ToolchainProbe {
    fn name(&self) -> &'static str;
    fn probe(&self, env: &ProbeEnv) -> Result<Vec<Toolchain>, Error>;
}

macro_rules! stub_probe {
    ($probe:ident, $name:literal) => {
        pub struct $probe;

        impl ToolchainProbe for $probe {
            fn name(&self) -> &'static str {
                $name
            }
            fn probe(&self, _env: &ProbeEnv) -> Result<Vec<Toolchain>, Error> {
                Err(Error::Unimplemented(self.name()))
            }
        }
    };
}

stub_probe!(MsvcProbe, "msvc (vswhere)");

pub fn default_probes() -> Vec<Box<dyn ToolchainProbe>> {
    vec![
        Box::new(EnvProbe),
        Box::new(AppleProbe),
        Box::new(GccProbe),
        Box::new(ClangProbe),
        Box::new(MsvcProbe),
    ]
}

pub fn detect(env: &ProbeEnv) -> (Vec<Toolchain>, Vec<Error>) {
    detect_with(env, &default_probes())
}

fn detect_with(env: &ProbeEnv, probes: &[Box<dyn ToolchainProbe>]) -> (Vec<Toolchain>, Vec<Error>) {
    let mut found = Vec::new();
    let mut errors = Vec::new();
    for probe in probes {
        match probe.probe(env) {
            Ok(mut candidates) => {
                candidates.sort_by(|a, b| a.cc.cmp(&b.cc));
                found.extend(candidates);
            }
            Err(error) => errors.push(error),
        }
    }
    (found, errors)
}

#[cfg(test)]
mod tests {
    use boba_abi::CompilerFamily;
    use boba_core::Version;

    use super::*;

    struct FakeProbe(Toolchain);

    impl ToolchainProbe for FakeProbe {
        fn name(&self) -> &'static str {
            "fake"
        }
        fn probe(&self, env: &ProbeEnv) -> Result<Vec<Toolchain>, Error> {
            assert!(env.vars.contains_key("CC"));
            Ok(vec![self.0.clone()])
        }
    }

    #[test]
    fn probes_explicit_compilers_first_and_apple_sdk_before_path_compilers() {
        assert_eq!(
            default_probes()
                .iter()
                .map(|probe| probe.name())
                .collect::<Vec<_>>(),
            [
                "env-vars (CC/CXX)",
                "apple (xcrun)",
                "gcc",
                "clang",
                "msvc (vswhere)"
            ]
        );
    }

    #[test]
    fn aggregates_candidates_and_errors_without_short_circuiting() {
        let env = ProbeEnv {
            vars: BTreeMap::from([("CC".into(), "cc".into())]),
            ..ProbeEnv::default()
        };
        let candidate = Toolchain {
            compiler: CompilerId {
                family: CompilerFamily::Clang,
                version: Version::new(19, 0, 0),
            },
            cc: "cc".into(),
            cxx: None,
            linker: None,
            archiver: None,
            target: Target::host(),
            runtime: None,
            cxx_stdlib: None,
            apple_sdk: None,
        };
        let (found, errors) = detect_with(
            &env,
            &[Box::new(EnvProbe), Box::new(FakeProbe(candidate.clone()))],
        );
        assert_eq!(found, [candidate]);
        assert!(matches!(
            errors.as_slice(),
            [Error::CompilerNotFound(name)] if name == "cc"
        ));
        let (found, errors) = detect(&env);
        assert!(found.is_empty());
        assert!(
            errors
                .iter()
                .any(|error| matches!(error, Error::CompilerNotFound(_)))
        );
        let (found, errors) = detect_with(&env, &[]);
        assert!(found.is_empty() && errors.is_empty());
    }
}
