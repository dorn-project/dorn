//! Models build graphs and backend phases. Does not resolve versions or install artifacts into the user prefix.

mod autotools;
mod cmake;
mod executor;
pub mod ide;
mod meson;
mod recipe;
pub mod staging;

use std::{
    cmp::Reverse,
    collections::{BTreeMap, BinaryHeap},
    path::{Path, PathBuf},
};

use boba_abi::{AbiProfile, CRuntime};
use boba_cache::BuildKey;
use boba_core::{Arch, Os, PackageId, Target, Version};
use boba_toolchain::{ProbeEnv, Toolchain};

pub use autotools::AutotoolsBackend;
pub use cmake::CMakeBackend;
pub use executor::{ExecutionContext, execute};
pub use meson::MesonBackend;
pub use recipe::RecipeBackend;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("build graph contains a cycle")]
    Cycle,
    #[error("unit {unit} references nonexistent dependency {dependency}")]
    InvalidDependency { unit: usize, dependency: usize },
    #[error("build I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("configure option {option}: {reason}")]
    ConfigureOption { option: String, reason: String },
    #[error("{0} was not found on PATH")]
    ProgramNotFound(&'static str),
    #[error("{0} is not supported on this platform")]
    UnsupportedPlatform(&'static str),
    #[error("cross-compilation from {host} to {target} is not supported")]
    UnsupportedCross { host: String, target: String },
    #[error("cross-compilation cannot run recipe steps for {0:?}")]
    CrossRecipeSteps(PackageId),
    #[error(
        "recipe step sandbox is unavailable; install bubblewrap on Linux or pass --allow-unsandboxed"
    )]
    SandboxUnavailable,
    #[error("could not run {program} {phase}; log: {log:?}: {source}")]
    CommandIo {
        program: &'static str,
        phase: &'static str,
        log: PathBuf,
        source: std::io::Error,
    },
    #[error("{program} {phase} failed ({status}); log: {log:?}\n{tail}")]
    CommandFailed {
        program: &'static str,
        phase: &'static str,
        log: PathBuf,
        status: std::process::ExitStatus,
        tail: String,
    },
    #[error(transparent)]
    Staging(#[from] staging::Error),
    #[error(transparent)]
    Cas(#[from] boba_cas::Error),
    #[error(transparent)]
    Cache(#[from] boba_cache::Error),
    #[error("missing locked source checksum for {0:?}")]
    MissingSource(PackageId),
    #[error("dependency binary is no longer cached: {0:?}")]
    MissingBinary(PackageId),
    #[error("native recipe: {0}")]
    Recipe(String),
    #[error("unimplemented: {0}")]
    Unimplemented(&'static str),
}

#[derive(Clone, Debug)]
pub struct BuildUnit {
    pub package: PackageId,
    pub key: BuildKey,
    pub deps: Vec<usize>,
}

#[derive(Clone, Debug, Default)]
pub struct BuildGraph {
    pub units: Vec<BuildUnit>,
}

impl BuildGraph {
    pub fn topological_order(&self) -> Result<Vec<usize>, Error> {
        let mut pending = Vec::with_capacity(self.units.len());
        let mut dependents = vec![Vec::new(); self.units.len()];
        let mut ready = BinaryHeap::new();

        for (index, unit) in self.units.iter().enumerate() {
            pending.push(unit.deps.len());
            if unit.deps.is_empty() {
                ready.push(Reverse(index));
            }
            for &dependency in &unit.deps {
                dependents
                    .get_mut(dependency)
                    .ok_or(Error::InvalidDependency {
                        unit: index,
                        dependency,
                    })?
                    .push(index);
            }
        }

        let mut order = Vec::with_capacity(self.units.len());
        while let Some(Reverse(index)) = ready.pop() {
            order.push(index);
            for &dependent in &dependents[index] {
                pending[dependent] -= 1;
                if pending[dependent] == 0 {
                    ready.push(Reverse(dependent));
                }
            }
        }
        if order.len() != self.units.len() {
            return Err(Error::Cycle);
        }
        Ok(order)
    }
}

pub struct BuildContext {
    pub package: PackageId,
    pub source_dir: PathBuf,
    pub build_dir: PathBuf,
    pub install_dir: PathBuf,
    pub toolchain: Toolchain,
    pub host: Target,
    pub abi: AbiProfile,
    pub profile: String,
    pub options: BTreeMap<String, String>,
    pub dependency_prefixes: Vec<PathBuf>,
    pub env: ProbeEnv,
    pub jobs: usize,
    pub allow_unsandboxed: bool,
}

impl BuildContext {
    fn cross_arch(&self) -> Result<Option<&'static str>, Error> {
        cross_arch(&self.host, &self.toolchain.target)
    }
}

fn cross_arch(host: &Target, target: &Target) -> Result<Option<&'static str>, Error> {
    if host == target {
        return Ok(None);
    }
    match (&host.os, &target.os, &target.arch) {
        (Os::Linux, Os::Linux, Arch::Aarch64) => Ok(Some("aarch64")),
        (Os::Linux, Os::Linux, Arch::X86_64) => Ok(Some("x86_64")),
        (Os::Macos, Os::Macos, Arch::Aarch64) => Ok(Some("arm64")),
        (Os::Macos, Os::Macos, Arch::X86_64) => Ok(Some("x86_64")),
        _ => Err(Error::UnsupportedCross {
            host: host.to_string(),
            target: target.to_string(),
        }),
    }
}

impl BuildContext {
    fn darwin_sdk_path(&self) -> Option<&Path> {
        if self.toolchain.target.os != Os::Macos {
            return None;
        }
        self.toolchain
            .apple_sdk
            .as_ref()
            .map(|sdk| sdk.path.as_path())
    }

    fn darwin_target(&self) -> Option<(&'static str, &Version)> {
        if self.toolchain.target.os != Os::Macos {
            return None;
        }
        let arch = match self.toolchain.target.arch {
            Arch::Aarch64 => "arm64",
            Arch::X86_64 => "x86_64",
            Arch::Other(_) => return None,
        };
        let CRuntime::Darwin { min_os } = self.toolchain.runtime.as_ref()? else {
            return None;
        };
        Some((arch, min_os))
    }
}

pub trait BuildBackend {
    fn name(&self) -> &'static str;
    fn configure(&self, context: &BuildContext) -> Result<(), Error>;
    fn build(&self, context: &BuildContext) -> Result<(), Error>;
    fn install(&self, context: &BuildContext) -> Result<(), Error>;
    fn non_hermetic(&self, _context: &BuildContext) -> Result<bool, Error> {
        Ok(false)
    }
}

macro_rules! stub_backend {
    ($backend:ident, $name:literal) => {
        pub struct $backend;

        impl BuildBackend for $backend {
            fn name(&self) -> &'static str {
                $name
            }
            fn configure(&self, _context: &BuildContext) -> Result<(), Error> {
                Err(Error::Unimplemented(concat!($name, " configure")))
            }
            fn build(&self, _context: &BuildContext) -> Result<(), Error> {
                Err(Error::Unimplemented(concat!($name, " build")))
            }
            fn install(&self, _context: &BuildContext) -> Result<(), Error> {
                Err(Error::Unimplemented(concat!($name, " install")))
            }
        }
    };
}

stub_backend!(MsBuildBackend, "msbuild");

#[cfg(test)]
mod tests {
    use boba_cache::BuildKeyInput;
    use boba_core::{Digest, SourceId, Version};

    use super::*;

    fn graph(deps: &[&[usize]]) -> BuildGraph {
        let package = PackageId {
            name: "test".parse().unwrap(),
            version: Version::new(1, 0, 0),
            source: SourceId::path("source").unwrap(),
        };
        let key = BuildKey::compute(&BuildKeyInput {
            package: package.clone(),
            source_checksum: Digest::of(b"source"),
            abi_fingerprint: Digest::of(b"abi"),
            options: BTreeMap::new(),
            dependency_keys: Vec::new(),
        });
        BuildGraph {
            units: deps
                .iter()
                .map(|deps| BuildUnit {
                    package: package.clone(),
                    key,
                    deps: deps.to_vec(),
                })
                .collect(),
        }
    }

    #[test]
    fn picks_lowest_ready_index_after_each_dependency() {
        assert_eq!(
            graph(&[&[2, 2], &[2], &[], &[0], &[]])
                .topological_order()
                .unwrap(),
            [2, 0, 1, 3, 4]
        );
        assert!(graph(&[]).topological_order().unwrap().is_empty());
    }

    #[test]
    fn reports_cycles_and_invalid_edges() {
        assert!(matches!(
            graph(&[&[], &[2], &[1]]).topological_order(),
            Err(Error::Cycle)
        ));
        assert!(matches!(
            graph(&[&[3]]).topological_order(),
            Err(Error::InvalidDependency {
                unit: 0,
                dependency: 3
            })
        ));
    }
}
