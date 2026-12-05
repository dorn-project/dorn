use boba_abi::AbiProfile;
use microlp::{ComparisonOp, OptimizationDirection, Problem, Variable};

use super::*;

/// Experimental target-local optimizer for feature-free dependency graphs.
/// Variant estimates are independent of the other selected versions.
pub struct ExactSolver<'a> {
    pub abis: &'a [AbiProfile],
    pub variants: &'a dyn Fn(&Target, &PackageId) -> Vec<BuildVariant>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BuildVariant {
    pub options: BTreeMap<String, String>,
    pub compile_cost: u32,
    /// Producer profiles available for this package ID and these exact options.
    pub cached_abis: Vec<AbiProfile>,
}

impl BuildVariant {
    pub fn cached_abi(&self, consumer: &AbiProfile) -> Option<&AbiProfile> {
        let c_only = self.options.get("boba.language").is_some_and(|v| v == "c");
        self.cached_abis
            .iter()
            .find(|abi| *abi == consumer)
            .or_else(|| {
                self.cached_abis
                    .iter()
                    .find(|abi| consumer.compatible_for_language(abi, c_only))
            })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SelectedVariant {
    pub target: Target,
    pub package: PackageId,
    pub options: BTreeMap<String, String>,
}

impl Solver for ExactSolver<'_> {
    fn name(&self) -> &'static str {
        "exact-milp"
    }

    fn solve(&self, req: &ResolveRequest, registries: &Registries) -> Result<Lockfile, Error> {
        Ok(self.solve_with_variants(req, registries)?.0)
    }
}

impl ExactSolver<'_> {
    /// Return the chosen options alongside the version lock, without changing its format.
    pub fn solve_with_variants(
        &self,
        req: &ResolveRequest,
        registries: &Registries,
    ) -> Result<(Lockfile, Vec<SelectedVariant>), Error> {
        let mut variants = Vec::new();
        let lock = solve(req, registries, Some((self, &mut variants)))?;
        Ok((lock, variants))
    }

    pub(super) fn select(
        &self,
        provider: &Provider<'_>,
        selected_variants: &mut Vec<SelectedVariant>,
    ) -> Result<Selection, Error> {
        let target = provider.target;
        let mandatory = |dep: &&DependencySpec| !dep.optional;
        let roots: Vec<_> = provider
            .roots
            .iter()
            .flat_map(|root| active(&root.dependencies, target).filter(mandatory))
            .collect();
        if roots.iter().any(|dep| !dep.features.is_empty()) {
            return Err(Error::Unimplemented("exact resolution with features"));
        }
        if roots.is_empty() {
            return Ok(Selection::new());
        }
        let mut pending: Vec<_> = roots.iter().map(|dep| (*dep).clone()).collect();
        let mut graph = BTreeMap::new();
        let mut visited = BTreeSet::new();
        let mut unsupported = BTreeSet::new();
        let mut missing_registries = BTreeSet::new();
        while let Some(dep) = pending.pop() {
            let key = dep_key(&dep);
            if missing_registries.contains(&key.source) {
                continue;
            }
            if let std::collections::btree_map::Entry::Vacant(entry) = graph.entry(key.clone()) {
                match provider.catalog.with_versions(&key, Clone::clone) {
                    Ok(versions) => entry.insert(versions),
                    Err(Error::MissingRegistry(source))
                        if !roots.iter().any(|dep| dep.source == source) =>
                    {
                        missing_registries.insert(source);
                        continue;
                    }
                    Err(error) => return Err(error),
                };
            }
            for (version, summary) in &graph[&key] {
                if !dep.req.matches(version)
                    || roots
                        .iter()
                        .any(|root| dep_key(root) == key && !root.req.matches(version))
                    || !visited.insert(summary.id.clone())
                {
                    continue;
                }
                if !summary.features.is_empty() {
                    unsupported.insert(summary.id.clone());
                }
                for child in active(&summary.dependencies, target).filter(mandatory) {
                    if !child.features.is_empty() {
                        unsupported.insert(summary.id.clone());
                    }
                    pending.push(child.clone());
                }
            }
        }

        let mut abis = self.abis.iter().filter(|abi| &abi.target == target);
        let abi = abis
            .next()
            .ok_or(Error::Request("exact solver requires an ABI per target"))?;
        if abis.next().is_some() {
            return Err(Error::Request("exact solver requires one ABI per target"));
        }
        let distance_weight = 1 + graph
            .values()
            .map(|v| v.len().saturating_sub(1) as u64)
            .sum::<u64>();
        let compile_weight = distance_weight.saturating_mul(1 + graph.len() as u64);
        let mut problem = Problem::new(OptimizationDirection::Minimize);
        let mut variables = BTreeMap::<_, BTreeMap<_, Variable>>::new();
        let mut blocked = Vec::new();
        let mut options = BTreeMap::new();
        let mut bound = 0u64;
        for (key, versions) in &graph {
            let mut choices = BTreeMap::new();
            let mut max = 0;
            for (rank, (version, summary)) in versions.iter().rev().enumerate() {
                if !visited.contains(&summary.id) {
                    continue;
                }
                let issue = if unsupported.contains(&summary.id) {
                    Some(Error::Unimplemented("exact resolution with features"))
                } else if missing_registries.is_empty() {
                    None
                } else {
                    active(&summary.dependencies, target)
                        .filter(mandatory)
                        .find(|dep| missing_registries.contains(&dep.source))
                        .map(|dep| Error::MissingRegistry(dep.source.clone()))
                };
                if let Some(issue) = issue {
                    let var = problem.add_binary_var(0.0);
                    choices.insert(version.clone(), var);
                    blocked.push((key, var, issue));
                    continue;
                }
                // Only versions affect the graph, so a worse variant cannot improve the solution.
                let (miss, relaxed, config) = (self.variants)(target, &summary.id)
                    .into_iter()
                    .map(|variant| {
                        let (miss, relaxed) = match variant.cached_abi(abi) {
                            Some(hit) => (0, u64::from(hit != abi)),
                            None => (u64::from(variant.compile_cost), 0),
                        };
                        (miss, relaxed, variant.options)
                    })
                    .min()
                    .ok_or(Error::Request(
                        "exact solver requires at least one build variant per version",
                    ))?;
                options.insert(&summary.id, config);
                let cost = miss
                    .saturating_mul(compile_weight)
                    .saturating_add(relaxed.saturating_mul(distance_weight))
                    .saturating_add(rank as u64);
                max = max.max(cost);
                choices.insert(version.clone(), problem.add_binary_var(cost as f64));
            }
            bound = bound.saturating_add(max);
            if !choices.is_empty() {
                problem.add_constraint(choices.values().map(|&v| (v, 1.0)), ComparisonOp::Le, 1.0);
            }
            variables.insert(key.clone(), choices);
        }
        if bound > (1 << 45) {
            return Err(Error::Request(
                "exact solver objective exceeds numeric range",
            ));
        }
        let allowed = |dep: &DependencySpec| {
            variables[&dep_key(dep)]
                .iter()
                .filter_map(|(version, &var)| dep.req.matches(version).then_some(var))
                .collect::<BTreeSet<_>>()
        };
        for dep in &roots {
            problem.add_constraint(
                allowed(dep).into_iter().map(|var| (var, 1.0)),
                ComparisonOp::Ge,
                1.0,
            );
        }
        let mut edges = Vec::new();
        for (key, versions) in &graph {
            let mut requirements = BTreeMap::<_, BTreeMap<_, BTreeSet<_>>>::new();
            for (version, summary) in versions {
                let Some(&parent) = variables[key].get(version) else {
                    continue;
                };
                for dep in active(&summary.dependencies, target).filter(mandatory) {
                    // Unknown registry contents cannot constrain the reachability witness.
                    if missing_registries.contains(&dep.source) {
                        continue;
                    }
                    let allowed = allowed(dep);
                    requirements
                        .entry(dep_key(dep))
                        .or_default()
                        .entry(parent)
                        .and_modify(|prior| prior.retain(|var| allowed.contains(var)))
                        .or_insert(allowed);
                }
            }
            if !blocked.is_empty() {
                for (child, parents) in &requirements {
                    edges.extend(parents.keys().map(|&parent| (key, child.clone(), parent)));
                }
            }
            for parents in requirements.values() {
                for allowed in parents.values().collect::<BTreeSet<_>>() {
                    // Mutually exclusive parent choices can share one bound, tightening the relaxation.
                    let mut terms: BTreeMap<_, _> = allowed.iter().map(|&var| (var, 1.0)).collect();
                    for (&parent, eligible) in parents {
                        if eligible.is_subset(allowed) {
                            *terms.entry(parent).or_default() -= 1.0;
                        }
                    }
                    problem.add_constraint(
                        terms.into_iter().filter(|(_, coef)| *coef != 0.0),
                        ComparisonOp::Ge,
                        0.0,
                    );
                }
            }
        }
        if !blocked.is_empty() {
            let reachable = reachable_issue(
                problem.clone(),
                roots.iter().map(|dep| dep_key(dep)).collect(),
                edges,
                &blocked,
            )
            .map_err(|error| Error::Conflict(format!("{target}: {error}")))?;
            if let Some(index) = reachable {
                return Err(blocked.swap_remove(index).2);
            }
            problem.add_constraint(
                blocked.into_iter().map(|(_, var, _)| (var, 1.0)),
                ComparisonOp::Eq,
                0.0,
            );
        }
        let solution = problem
            .solve()
            .map_err(|error| Error::Conflict(format!("{target}: {error}")))?;
        // Zero-cost, newest versions may be selected even if not needed. Keep only the root closure.
        let mut selected = Selection::new();
        let mut pending = roots;
        while let Some(dep) = pending.pop() {
            let key = dep_key(dep);
            let version = variables[&key]
                .iter()
                .find_map(|(version, &var)| (solution[var] > 0.5).then_some(version))
                .filter(|version| dep.req.matches(version))
                .ok_or(Error::Request("exact solver omitted an active dependency"))?;
            if selected.insert(key.clone(), version.clone()).is_none() {
                let summary = &graph[&key][version];
                let options = options
                    .remove(&summary.id)
                    .ok_or(Error::Request("exact solver omitted build options"))?;
                selected_variants.push(SelectedVariant {
                    target: target.clone(),
                    package: summary.id.clone(),
                    options,
                });
                pending.extend(active(&summary.dependencies, target).filter(mandatory));
            }
        }
        Ok(selected)
    }
}

fn reachable_issue(
    mut problem: Problem,
    roots: BTreeSet<PackageKey>,
    edges: Vec<(&PackageKey, PackageKey, Variable)>,
    blocked: &[(&PackageKey, Variable, Error)],
) -> Result<Option<usize>, microlp::Error> {
    // A unit of flow witnesses a path from a root to a selected release with a deferred error.
    let mut balances = BTreeMap::<PackageKey, BTreeMap<Variable, f64>>::new();
    let arc = |problem: &mut Problem, selected| {
        let flow = problem.add_var(0.0, (0.0, 1.0));
        problem.add_constraint([(flow, 1.0), (selected, -1.0)], ComparisonOp::Le, 0.0);
        flow
    };
    for key in roots {
        let supply = problem.add_var(0.0, (0.0, 1.0));
        balances.entry(key).or_default().insert(supply, 1.0);
    }
    for (parent, child, selected) in edges {
        if parent != &child {
            let flow = arc(&mut problem, selected);
            balances
                .entry(parent.clone())
                .or_default()
                .insert(flow, -1.0);
            balances.entry(child).or_default().insert(flow, 1.0);
        }
    }
    let sinks = blocked
        .iter()
        .map(|(key, selected, _)| {
            let flow = arc(&mut problem, *selected);
            balances
                .entry((*key).clone())
                .or_default()
                .insert(flow, -1.0);
            (flow, 1.0)
        })
        .collect::<Vec<_>>();
    problem.add_constraint(sinks.iter().copied(), ComparisonOp::Eq, 1.0);
    for balance in balances.into_values() {
        problem.add_constraint(balance, ComparisonOp::Eq, 0.0);
    }
    match problem.solve() {
        Ok(solution) => {
            Ok((0..sinks.len())
                .max_by(|&a, &b| solution[sinks[a].0].total_cmp(&solution[sinks[b].0])))
        }
        Err(microlp::Error::Infeasible) => Ok(None),
        Err(error) => Err(error),
    }
}
