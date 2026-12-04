//! Discovers toolchain candidates from an explicit probe environment. Does not choose an ABI or build packages.

use std::{collections::BTreeMap, env, path::PathBuf};

use boba_abi::CompilerId;
use boba_core::Target;

mod clang_cl;
mod msvc;

pub use clang_cl::ClangClProbe;
pub use msvc::{MsvcEnvironment, MsvcInstallation, MsvcProbe, installations as msvc_installations};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("unimplemented: {0}")]
    Unimplemented(&'static str),
    #[error("{probe}: {message}")]
    Probe {
        probe: &'static str,
        message: String,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Toolchain {
    pub compiler: CompilerId,
    pub cc: PathBuf,
    pub cxx: Option<PathBuf>,
    pub linker: Option<PathBuf>,
    pub archiver: Option<PathBuf>,
    pub target: Target,
}

#[derive(Clone, Debug, Default)]
pub struct ProbeEnv {
    pub path_dirs: Vec<PathBuf>,
    pub vars: BTreeMap<String, String>,
}

impl ProbeEnv {
    pub fn from_process() -> Self {
        let path_dirs = env::var_os("PATH")
            .map(|path| env::split_paths(&path).collect())
            .unwrap_or_default();
        let vars = env::vars_os()
            .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)))
            .collect();
        Self { path_dirs, vars }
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

stub_probe!(EnvProbe, "env-vars (CC/CXX)");
stub_probe!(GccProbe, "gcc");
stub_probe!(ClangProbe, "clang");
stub_probe!(AppleProbe, "apple (xcrun)");

pub fn default_probes() -> Vec<Box<dyn ToolchainProbe>> {
    vec![
        Box::new(EnvProbe),
        Box::new(GccProbe),
        Box::new(ClangProbe),
        Box::new(MsvcProbe),
        Box::new(ClangClProbe),
        Box::new(AppleProbe),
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
            Ok(candidates) => found.extend(candidates),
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
        };
        let (found, errors) = detect_with(
            &env,
            &[Box::new(GccProbe), Box::new(FakeProbe(candidate.clone()))],
        );
        assert_eq!(found, [candidate]);
        assert!(matches!(errors.as_slice(), [Error::Unimplemented("gcc")]));
        let (found, errors) = detect(&env);
        assert!(found.is_empty());
        assert_eq!(errors.len(), 4);
        let (found, errors) = detect_with(&env, &[]);
        assert!(found.is_empty() && errors.is_empty());
    }
}
