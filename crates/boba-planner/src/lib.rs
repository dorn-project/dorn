//! Plans build and fetch actions for a locked target. Does not resolve versions or execute actions.

use std::collections::{BTreeMap, BTreeSet};

use boba_abi::AbiProfile;
use boba_cache::{BinaryCache, BuildKey, BuildKeyInput};
use boba_core::{PackageId, PackageKey, Target};
use boba_lockfile::{Lockfile, TargetGraph};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Lock(#[from] boba_lockfile::Error),
    #[error(transparent)]
    Cache(#[from] boba_cache::Error),
    #[error("plan target does not match ABI target")]
    AbiTarget,
    #[error("locked target graph contains a dependency cycle")]
    Cycle,
    #[error("cannot plan {0:?} without a locked source checksum")]
    MissingChecksum(PackageId),
    #[error("cannot build {0:?} because it depends on the consumer")]
    ConsumerDependency(PackageId),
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
    pub key_input: BuildKeyInput,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Plan {
    pub target: Target,
    pub units: Vec<PlannedUnit>,
}

/// Lower is better; fields are compared in declaration order.
#[derive(Clone, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub struct Cost {
    pub cache_misses: usize,
    pub compile_cost: u64,
    pub abi_relaxations: usize,
    pub keys: Vec<BuildKey>,
}

impl Cost {
    pub fn objective(&self) -> (usize, u64, usize) {
        (self.cache_misses, self.compile_cost, self.abi_relaxations)
    }
}

pub trait CostModel {
    fn compile_cost(&self, unit: &PlannedUnit) -> u64;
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

pub struct JointPlanner;

impl JointPlanner {
    pub fn cost(
        &self,
        request: &PlanRequest<'_>,
        cache: &dyn BinaryCache,
        model: &dyn CostModel,
    ) -> Result<Cost, Error> {
        let plan = GreedyPlanner.plan(request, cache, model)?;
        let mut cost = Cost::default();
        for unit in &plan.units {
            match unit.action {
                Action::BuildFromSource { .. } => {
                    cost.cache_misses += 1;
                    cost.compile_cost = cost.compile_cost.saturating_add(model.compile_cost(unit));
                }
                Action::FetchBinary { key } if key != BuildKey::compute(&unit.key_input) => {
                    cost.abi_relaxations += 1;
                }
                Action::FetchBinary { .. } => {}
            }
            cost.keys.push(unit.key);
        }
        cost.keys.sort_unstable();
        Ok(cost)
    }

    pub fn choose<'a>(
        &self,
        candidates: impl IntoIterator<Item = PlanRequest<'a>>,
        cache: &dyn BinaryCache,
        model: &dyn CostModel,
    ) -> Result<Option<&'a Lockfile>, Error> {
        let mut best = None;
        for request in candidates {
            let cost = self.cost(&request, cache, model)?;
            let rank = (cost, request.lock.to_string()?);
            if best.as_ref().is_none_or(|(current, _)| rank < *current) {
                best = Some((rank, request.lock));
            }
        }
        Ok(best.map(|(_, lock)| lock))
    }
}

impl GreedyPlanner {
    pub fn validate_build_order(&self, lock: &Lockfile, target: &Target) -> Result<(), Error> {
        Self::build_order(&lock.graph_for(target)?).map(|_| ())
    }

    fn build_order(graph: &TargetGraph<'_>) -> Result<(Vec<usize>, Vec<Vec<usize>>), Error> {
        let count = graph.packages.len();
        let mut dependencies = vec![Vec::new(); count];
        let mut dependents = vec![Vec::new(); count];
        for &(from, to) in &graph.edges {
            dependencies[from].push(to);
            dependents[to].push(from);
        }
        let mut pending: Vec<_> = dependencies.iter().map(Vec::len).collect();
        let mut ready: BTreeSet<_> = (0..count).filter(|&index| pending[index] == 0).collect();
        let mut order = Vec::with_capacity(count);
        while let Some(index) = ready.pop_first() {
            order.push(index);
            for &dependent in &dependents[index] {
                pending[dependent] -= 1;
                if pending[dependent] == 0 {
                    ready.insert(dependent);
                }
            }
        }
        if order.len() != count {
            return Err(Error::Cycle);
        }
        Ok((order, dependencies))
    }
}

impl Planner for GreedyPlanner {
    fn plan(
        &self,
        req: &PlanRequest<'_>,
        cache: &dyn BinaryCache,
        _cost: &dyn CostModel,
    ) -> Result<Plan, Error> {
        let graph = req.lock.graph_for(&req.target)?;
        if req.target != req.abi.target {
            return Err(Error::AbiTarget);
        }
        let (order, dependencies) = Self::build_order(&graph)?;
        let mut units: Vec<PlannedUnit> = Vec::new();
        let mut unit_index = vec![None; graph.packages.len()];
        let abi_fingerprint = req.abi.fingerprint();
        for index in order {
            let locked = graph.packages[index];
            if req
                .lock
                .roots
                .iter()
                .any(|root| root.source == locked.source)
            {
                continue;
            }
            let package = PackageId {
                name: locked.name.clone(),
                version: locked.version.clone(),
                source: locked.source.clone(),
            };
            let deps = dependencies[index]
                .iter()
                .map(|&dep| {
                    unit_index[dep].ok_or_else(|| Error::ConsumerDependency(package.clone()))
                })
                .collect::<Result<Vec<usize>, _>>()?;
            let mut config = req
                .configs
                .get(&package.key())
                .and_then(|variants| variants.first())
                .cloned()
                .unwrap_or_else(|| BuildConfig {
                    profile: "release".into(),
                    options: BTreeMap::new(),
                });
            for (feature, targets) in &locked.features {
                if targets.contains(&req.target) {
                    config
                        .options
                        .insert(format!("feature.{feature}"), "ON".into());
                }
            }
            let mut options: BTreeMap<_, _> = config
                .options
                .iter()
                .map(|(name, value)| {
                    let key = if name.starts_with("feature.") {
                        name.clone()
                    } else {
                        format!("option.{name}")
                    };
                    (key, value.clone())
                })
                .collect();
            options.insert("profile".into(), config.profile.clone());
            let key_input = BuildKeyInput {
                package: package.clone(),
                source_checksum: locked
                    .checksum
                    .ok_or_else(|| Error::MissingChecksum(package.clone()))?,
                abi_fingerprint,
                options,
                dependency_keys: deps.iter().map(|&dep| units[dep].key).collect(),
            };
            let exact = BuildKey::compute(&key_input);
            let hit = if cache.lookup(&exact)?.is_some() {
                Some(exact)
            } else {
                cache.compatible_key(
                    &key_input,
                    &req.abi,
                    config
                        .options
                        .get("boba.language")
                        .is_some_and(|value| value == "c"),
                )?
            };
            let key = hit.unwrap_or(exact);
            let action = hit.map_or(Action::BuildFromSource { key }, |key| Action::FetchBinary {
                key,
            });
            unit_index[index] = Some(units.len());
            units.push(PlannedUnit {
                package,
                config,
                key,
                action,
                deps,
                key_input,
            });
        }
        Ok(Plan {
            target: req.target.clone(),
            units,
        })
    }
}

#[cfg(test)]
mod tests;
