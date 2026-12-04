//! Resolves dependency requests to a lockfile. Does not build or install packages.

use boba_core::{DependencySpec, Target};
use boba_lockfile::Lockfile;
use boba_registry::Registry;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("dependency conflict: {0}")]
    Conflict(String),
    #[error("unimplemented: {0}")]
    Unimplemented(&'static str),
}

#[derive(Clone, Debug)]
pub struct ResolveRequest {
    pub roots: Vec<DependencySpec>,
    pub targets: Vec<Target>,
    pub locked: Option<Lockfile>,
    pub policy: VersionPolicy,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VersionPolicy {
    Newest,
    PreferLocked,
    Minimal,
}

/// The same request and registry contents must produce byte-identical locks.
pub trait Solver {
    fn name(&self) -> &'static str;
    fn solve(&self, req: &ResolveRequest, registry: &dyn Registry) -> Result<Lockfile, Error>;
}

/// Baseline universal solver: evaluate dependency cfgs across all requested targets.
/// Fork package versions per target only when unavoidable. ABI and build configuration
/// are planner inputs, not part of this baseline.
pub struct PubGrubSolver;

impl Solver for PubGrubSolver {
    fn name(&self) -> &'static str {
        "pubgrub"
    }

    fn solve(&self, _req: &ResolveRequest, _registry: &dyn Registry) -> Result<Lockfile, Error> {
        Err(Error::Unimplemented("pubgrub solver"))
    }
}
