//! Plans build and fetch actions for a locked target. Does not resolve versions or execute actions.
//!
//! Future joint optimization of versions, ABI, configurations, compile cost, and cache reuse can
//! implement a resolver Solver here, using Planner and CostModel to score candidate locks.
//! The resolver must not depend on this crate; this crate may depend on the resolver later.

use std::collections::BTreeMap;

use boba_abi::AbiProfile;
use boba_cache::{BinaryCache, BuildKey};
use boba_core::{PackageId, PackageKey, Target};
use boba_lockfile::Lockfile;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("unimplemented: {0}")]
    Unimplemented(&'static str),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BuildConfig {
    pub profile: String,
    pub options: BTreeMap<String, String>,
}

pub struct PlanRequest<'a> {
    pub lock: &'a Lockfile,
    pub target: Target,
    pub abi: AbiProfile,
    /// Allowed variants by source-aware package key; the first variant is the default.
    pub configs: BTreeMap<PackageKey, Vec<BuildConfig>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Action {
    FetchBinary { key: BuildKey },
    BuildFromSource { key: BuildKey },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlannedUnit {
    pub package: PackageId,
    pub config: BuildConfig,
    pub key: BuildKey,
    pub action: Action,
    pub deps: Vec<usize>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Plan {
    pub target: Target,
    pub units: Vec<PlannedUnit>,
}

/// Cost has no intrinsic order; an optimizer must document its lexicographic or weighted rule.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cost {
    pub build_seconds: f64,
    pub download_bytes: u64,
}

pub trait CostModel {
    fn estimate(&self, unit: &PlannedUnit, cache_hit: bool) -> Cost;
}

pub trait Planner {
    fn plan(
        &self,
        req: &PlanRequest<'_>,
        cache: &dyn BinaryCache,
        cost: &dyn CostModel,
    ) -> Result<Plan, Error>;
}

pub struct GreedyPlanner;

impl Planner for GreedyPlanner {
    fn plan(
        &self,
        _req: &PlanRequest<'_>,
        _cache: &dyn BinaryCache,
        _cost: &dyn CostModel,
    ) -> Result<Plan, Error> {
        Err(Error::Unimplemented(
            "greedy planner: default config, prefer cache hits",
        ))
    }
}
