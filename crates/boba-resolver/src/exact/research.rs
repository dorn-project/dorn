//! Benchmark-only compile-miss relaxations and certificates.

use super::*;

#[derive(Default)]
pub struct MissRelaxation {
    pub weights: BTreeMap<PackageId, f64>,
    pub estimate: f64,
    pub lower_bound: u64,
}

pub(super) type BoundObserver<'a> = dyn FnMut(u64, Option<MissRelaxation>) + 'a;

/// Measure separable and component LP lower bounds on compile-miss cost.
pub fn miss_bounds(
    solver: &ExactSolver<'_>,
    req: &ResolveRequest,
    registries: &Registries,
    mut component_bound: impl FnMut(u64, Option<f64>),
) -> Result<(), Error> {
    visit_relaxation(solver, req, registries, false, &mut |cheap, lp| {
        component_bound(cheap, lp.map(|value| value.estimate));
    })
}

pub fn miss_relaxation(
    solver: &ExactSolver<'_>,
    req: &ResolveRequest,
    registries: &Registries,
) -> Result<MissRelaxation, Error> {
    let mut result = MissRelaxation::default();
    visit_relaxation(solver, req, registries, true, &mut |_, lp| {
        if let Some(value) = lp {
            result.weights.extend(value.weights);
            result.estimate += value.estimate;
            result.lower_bound += value.lower_bound;
        }
    })?;
    Ok(result)
}

fn visit_relaxation(
    solver: &ExactSolver<'_>,
    req: &ResolveRequest,
    registries: &Registries,
    certify: bool,
    component_bound: &mut BoundObserver<'_>,
) -> Result<(), Error> {
    let catalog = Catalog {
        registries,
        entries: RefCell::default(),
    };
    let targets: BTreeMap<_, _> = req
        .roots
        .iter()
        .flat_map(|root| &root.targets)
        .map(|target| (target.to_string(), target))
        .collect();
    for target in targets.into_values() {
        let roots: Vec<_> = req
            .roots
            .iter()
            .filter(|root| root.targets.contains(target))
            .collect();
        let mut model = CandidateGraph::load(target, &roots, &catalog, &BTreeSet::new())?;
        if !model.unsupported.is_empty() || !model.missing_registries.is_empty() {
            return Err(Error::Request(
                "bounds require a complete feature-free model",
            ));
        }
        model.reduce_domains(target)?;
        let components = model.components(target);
        for component in model.split(components) {
            solver.select(
                target,
                component,
                &mut Vec::new(),
                Some((certify, component_bound)),
                None,
            )?;
        }
    }
    Ok(())
}

pub(super) fn solve_relaxation(
    target: &Target,
    (graph, required, visited): (
        &BTreeMap<PackageKey, Versions>,
        BTreeSet<PackageKey>,
        &BTreeSet<PackageId>,
    ),
    (variables, package_min): (ReleaseVariables, BTreeMap<&PackageKey, u64>),
    (problem, costs, rows): (Problem, Vec<u64>, Vec<Row>),
    (certify, emit): (bool, &mut BoundObserver<'_>),
) -> Result<Selection, Error> {
    let mut forced = required.clone();
    let mut pending: Vec<_> = required.into_iter().collect();
    while let Some(key) = pending.pop() {
        let mut releases = graph[&key].values().filter(|s| visited.contains(&s.id));
        let children = |s: &PackageSummary| {
            mandatory_dependencies(&s.dependencies, target)
                .map(dep_key)
                .collect::<BTreeSet<_>>()
        };
        if let Some(first) = releases.next() {
            let mut common = children(first);
            for release in releases {
                common.retain(|child| {
                    mandatory_dependencies(&release.dependencies, target)
                        .any(|dep| dep_key(dep) == *child)
                });
            }
            pending.extend(
                common
                    .into_iter()
                    .filter(|child| forced.insert(child.clone())),
            );
        }
    }
    let cheap = forced.iter().filter_map(|key| package_min.get(key)).sum();
    emit(cheap, None);
    let lp = problem
        .solve()
        .map_err(|error| Error::Conflict(format!("{target}: {error}")))?;
    let weights = if certify {
        graph
            .iter()
            .flat_map(|(key, releases)| {
                variables[key]
                    .iter()
                    .map(|(version, &var)| (releases[version].id.clone(), lp[var]))
            })
            .collect()
    } else {
        BTreeMap::new()
    };
    let certified = if certify && lp.objective() > cheap as f64 {
        certify_bound(&costs, &rows, &lp)
            .unwrap_or(cheap)
            .max(cheap)
    } else {
        cheap
    };
    emit(
        0,
        Some(MissRelaxation {
            weights,
            estimate: lp.objective(),
            lower_bound: certified,
        }),
    );
    Ok(Selection::new())
}

fn certify_bound(costs: &[u64], rows: &[Row], primal: &microlp::Solution) -> Option<u64> {
    let mut dual = Problem::new(OptimizationDirection::Maximize);
    let mut columns = vec![Vec::new(); costs.len()];
    let mut objective = Vec::new();
    for (terms, op, rhs) in rows {
        let value: f64 = terms.iter().map(|&(var, coef)| primal[var] * coef).sum();
        if (value - rhs).abs() > 1e-6 {
            continue;
        }
        let sign = match op {
            ComparisonOp::Ge => 1.0,
            ComparisonOp::Le => -1.0,
            ComparisonOp::Eq => return None,
        };
        let price = dual.add_var(sign * rhs, (0.0, f64::INFINITY));
        objective.push((price, (sign * rhs) as i128));
        for &(var, coefficient) in terms {
            columns[var.idx()].push((price, sign * coefficient));
        }
    }
    for (column, &cost) in columns.iter().zip(costs) {
        if !column.is_empty() {
            dual.add_constraint(column.iter().copied(), ComparisonOp::Le, cost as f64);
        }
    }
    let solution = dual.solve().ok()?;
    const SCALE: i128 = 1 << 24;
    let price = |var: Variable| {
        let value = (solution[var].max(0.0) * SCALE as f64).round();
        (value.is_finite() && value <= i64::MAX as f64).then_some(value as i128)
    };
    let mut bound = 0i128;
    for (var, coef) in objective {
        bound += coef * price(var)?;
    }
    // Minimize each reduced cost independently over x in [0, 1], using exact arithmetic.
    for (column, &cost) in columns.iter().zip(costs) {
        let mut reduced = i128::from(cost) * SCALE;
        for &(var, coef) in column {
            reduced -= coef as i128 * price(var)?;
        }
        bound += reduced.min(0);
    }
    u64::try_from((bound + SCALE - 1).div_euclid(SCALE).max(0)).ok()
}

#[cfg(test)]
#[test]
fn fractional_lp_certificate_rounds_up_for_integer_miss_cost() {
    let mut problem = Problem::new(OptimizationDirection::Minimize);
    let vars = [(); 3].map(|()| problem.add_var(1.0, (0.0, 1.0)));
    let mut rows = Vec::new();
    for (a, b) in [(0, 1), (1, 2), (0, 2)] {
        add_row(
            &mut problem,
            Some(&mut rows),
            [(vars[a], 1.0), (vars[b], 1.0)].into_iter(),
            ComparisonOp::Ge,
            1.0,
        );
    }
    let primal = problem.solve().unwrap();
    assert_eq!(primal.objective(), 1.5);
    assert_eq!(certify_bound(&[1; 3], &rows, &primal), Some(2));
}
