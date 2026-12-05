use microlp::{ComparisonOp, OptimizationDirection, Problem, Variable};

use super::*;

/// Experimental target-local optimizer for feature-free dependency graphs.
/// The callback supplies the cost of a cache miss, or zero for a known hit.
/// It must not depend on the other selected versions.
pub struct ExactSolver<'a> {
    pub miss_cost: &'a dyn Fn(&Target, &PackageId) -> u32,
}

impl Solver for ExactSolver<'_> {
    fn name(&self) -> &'static str {
        "exact-milp"
    }

    fn solve(&self, req: &ResolveRequest, registries: &Registries) -> Result<Lockfile, Error> {
        solve(req, registries, Some(self))
    }
}

impl ExactSolver<'_> {
    pub(super) fn select(&self, provider: &Provider<'_>) -> Result<Selection, Error> {
        let target = provider.target;
        let mandatory = |dep: &&DependencySpec| !dep.optional;
        let roots: Vec<_> = provider
            .roots
            .iter()
            .flat_map(|root| active(&root.dependencies, target).filter(mandatory))
            .collect();
        let check_features = |dep: &DependencySpec| {
            if dep.features.is_empty() {
                Ok(())
            } else {
                Err(Error::Unimplemented("exact resolution with features"))
            }
        };
        for dep in &roots {
            check_features(dep)?;
        }
        let mut pending: BTreeSet<_> = roots.iter().map(|dep| dep_key(dep)).collect();
        let mut graph = BTreeMap::new();
        while let Some(key) = pending.pop_first() {
            if graph.contains_key(&key) {
                continue;
            }
            let versions = provider.catalog.with_versions(&key, Clone::clone)?;
            for summary in versions.values() {
                if !summary.features.is_empty() {
                    return Err(Error::Unimplemented("exact resolution with features"));
                }
                for dep in active(&summary.dependencies, target).filter(mandatory) {
                    check_features(dep)?;
                    pending.insert(dep_key(dep));
                }
            }
            graph.insert(key, versions);
        }
        if roots.is_empty() {
            return Ok(Selection::new());
        }

        let weight = 1 + graph
            .values()
            .map(|v| v.len().saturating_sub(1) as u64)
            .sum::<u64>();
        let mut problem = Problem::new(OptimizationDirection::Minimize);
        let mut variables = BTreeMap::<_, BTreeMap<_, Variable>>::new();
        let mut bound = 0u64;
        for (key, versions) in &graph {
            let mut choices = BTreeMap::new();
            let mut max = 0;
            for (rank, (version, summary)) in versions.iter().rev().enumerate() {
                let cost = u64::from((self.miss_cost)(target, &summary.id))
                    .saturating_mul(weight)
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
        for (key, versions) in &graph {
            let mut requirements = BTreeMap::<_, BTreeMap<_, BTreeSet<_>>>::new();
            for (version, summary) in versions {
                for dep in active(&summary.dependencies, target).filter(mandatory) {
                    let allowed = allowed(dep);
                    requirements
                        .entry(dep_key(dep))
                        .or_default()
                        .entry(variables[key][version])
                        .and_modify(|prior| prior.retain(|var| allowed.contains(var)))
                        .or_insert(allowed);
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
                pending
                    .extend(active(&graph[&key][version].dependencies, target).filter(mandatory));
            }
        }
        Ok(selected)
    }
}
