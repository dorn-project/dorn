//! Resolves dependency requests to a lockfile. Does not build or install packages.

use boba_core::{DependencySpec, Target};
use boba_lockfile::Lockfile;
use boba_registry::Registry;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("unimplemented: {0}")]
    Unimplemented(&'static str),
}

#[derive(Clone, Debug)]
pub struct ResolveOptions {
    pub target: Target,
    pub locked: Option<Lockfile>,
}

pub fn resolve(
    _root: &[DependencySpec],
    _registry: &dyn Registry,
    _opts: &ResolveOptions,
) -> Result<Lockfile, Error> {
    Err(Error::Unimplemented("pubgrub resolver"))
}
