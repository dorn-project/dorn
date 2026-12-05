use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, VecDeque},
    error::Error,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use boba_abi::AbiProfile;
use boba_core::{
    DependencySpec, Digest, PackageId, PackageKey, PackageName, PackageSummary, Target, Version,
};
use boba_lockfile::{LockedDependency, Lockfile};
use boba_planner::GreedyPlanner;
use boba_registry::MemoryRegistry;
use boba_resolver::{
    BuildVariant, ExactSolver, MissRelaxation, ModelFeatures, PreparedExact, Registries,
    ResolveRequest, ResolveRoot, ResolvoSolver, SelectedVariant, VersionPolicy,
};

pub struct Budget {
    pub started: Instant,
    pub seconds: u64,
    pub strategy: Strategy,
    /// Reject partial results when the wall-clock safety cap fires.
    pub deterministic: bool,
}

pub enum Strategy {
    Random(u64),
    CostGuided,
    Core,
    Lp(MissRelaxation),
}

pub fn lp_seed(
    request: &ResolveRequest,
    registries: &Registries,
    variants_for: &dyn Fn(&PackageId) -> Vec<BuildVariant>,
    abi: &AbiProfile,
) -> Result<(Lockfile, MissRelaxation), Box<dyn Error>> {
    let [root] = request.roots.as_slice() else {
        return Err("LP hybrid requires one root".into());
    };
    if root.targets.as_slice() != [abi.target.clone()] {
        return Err("LP hybrid requires one target".into());
    }
    let started = Instant::now();
    let lp = ExactSolver {
        abis: std::slice::from_ref(abi),
        variants: &|_, id| variants_for(id),
    }
    .miss_relaxation(request, registries)?;
    let relaxation = started.elapsed();
    let mut preferred = BTreeMap::<_, (&Version, f64)>::new();
    for (id, &weight) in &lp.weights {
        if weight <= 0.0 {
            continue;
        }
        let slot = preferred.entry(id.key()).or_insert((&id.version, weight));
        if (weight, &id.version) > (slot.1, slot.0) {
            *slot = (&id.version, weight);
        }
    }
    let preferred = preferred
        .into_iter()
        .map(|(key, (v, _))| (key, v.clone()))
        .collect();
    let (lock, stats) = ResolvoSolver.solve_preferring(request, registries, &preferred)?;
    if std::env::var_os("BOBA_BENCH_PROFILE").is_some() {
        eprintln!(
            "LP setup and solve {:.6}s; repair {:.6}s (encoding {:.6}s, solving {:.6}s)",
            relaxation.as_secs_f64(),
            (started.elapsed() - relaxation).as_secs_f64(),
            stats.encoding.as_secs_f64(),
            stats.solving.as_secs_f64(),
        );
    }
    Ok((lock, lp))
}

type Choice = (Version, BTreeMap<String, String>);
type Choices = BTreeMap<PackageName, Choice>;
type Releases = BTreeMap<PackageName, BTreeMap<Version, PackageSummary>>;
type Score = (u64, u64, u64);
const EXACT_BUDGET_FRACTION: f64 = 0.6;
const BLOCKER_UNITS_PER_MS: u64 = 800;

fn exact_estimate(features: &ModelFeatures) -> f64 {
    let setup = 0.02
        + 8e-6 * features.candidates as f64
        + 7e-6 * features.edges as f64
        + 1e-4 * features.component_variables.len() as f64;
    if let Some(transitions) = features.path_transitions {
        return setup + 1e-7 * transitions as f64;
    }
    let density = binding_density(features);
    let spread = f64::from(features.cost_spread);
    let coefficient =
        0.10 * (density.max(0.25) / 0.5).sqrt() * (0.6 + 0.4 * spread / (8.0 + spread));
    let component_work = features
        .component_variables
        .iter()
        .map(|&variables| coefficient * (variables as f64 / 2000.0).powf(1.5))
        .sum::<f64>();
    let row_work = 14e-6 * (features.variables as f64 + features.edges as f64);
    setup + component_work.min(row_work)
}

fn binding_density(features: &ModelFeatures) -> f64 {
    features.binding_edges as f64 / features.candidates.max(1) as f64
}

pub fn auto_choice(features: &ModelFeatures, seconds: u64) -> (bool, String) {
    let density = binding_density(features);
    let largest = features.component_variables.last().copied().unwrap_or(0);
    let estimate = exact_estimate(features);
    let allowance = seconds as f64 * EXACT_BUDGET_FRACTION;
    let exact = estimate <= allowance;
    if let Some(transitions) = features.path_transitions {
        return (
            exact,
            format!(
                "auto: estimated exact path {estimate:.3}s vs {allowance:.3}s allowance; at most {transitions} release transitions"
            ),
        );
    }
    let reason = format!(
        "auto: estimated exact {estimate:.3}s vs {allowance:.3}s allowance; candidates={}, variables={}, binding edges/candidate={density:.2}, cost spread={}, components={}, largest component={largest} variables",
        features.candidates,
        features.variables,
        features.cost_spread,
        features.component_variables.len(),
    );
    (exact, reason)
}

pub fn fallback_seed(
    request: &ResolveRequest,
    registries: &Registries,
) -> Result<Lockfile, Box<dyn Error>> {
    let [root] = request.roots.as_slice() else {
        return Err("Resolvo fallback requires one root".into());
    };
    let [target] = root.targets.as_slice() else {
        return Err("Resolvo fallback requires one target".into());
    };
    if request.policy != VersionPolicy::Newest || request.locked.is_some() {
        return Err("Resolvo fallback cannot preserve the prior-version policy".into());
    }
    let started = Instant::now();
    let (seed, stats) = ResolvoSolver.solve_validating(request, registries, |release| {
        crate::commands::build::build_backend(&release.id, &release.build.backend)
            .map(|_| ())
            .map_err(|_| boba_resolver::Error::Unimplemented("Resolvo fallback build backend"))
    })?;
    let validation = Instant::now();
    GreedyPlanner.validate_build_order(&seed, target)?;
    if std::env::var_os("BOBA_BENCH_PROFILE").is_some() {
        eprintln!(
            "fallback seed {:.6}s (encoding {:.6}s, solving {:.6}s, build order {:.6}s)",
            started.elapsed().as_secs_f64(),
            stats.encoding.as_secs_f64(),
            stats.solving.as_secs_f64(),
            validation.elapsed().as_secs_f64()
        );
    }
    Ok(seed)
}

pub fn hybrid(
    request: &ResolveRequest,
    registries: &Registries,
    variants_for: &dyn Fn(&PackageId) -> Vec<BuildVariant>,
    abi: Option<&AbiProfile>,
    budget: Budget,
    seed: Option<Lockfile>,
) -> Result<(Lockfile, Vec<SelectedVariant>), Box<dyn Error>> {
    let [root] = request.roots.as_slice() else {
        return Err("hybrid requires one root".into());
    };
    let start = Instant::now();
    let seed = match seed {
        Some(seed) => seed,
        None => {
            let (seed, stats) = ResolvoSolver.solve_with_stats(request, registries)?;
            if std::env::var_os("BOBA_BENCH_PROFILE").is_some() {
                eprintln!(
                    "seed {:.6}s (encoding {:.6}s, solving {:.6}s)",
                    start.elapsed().as_secs_f64(),
                    stats.encoding.as_secs_f64(),
                    stats.solving.as_secs_f64()
                );
            }
            seed
        }
    };
    search(root, registries, seed, variants_for, abi, budget)
}

pub fn search(
    root: &ResolveRoot,
    registries: &Registries,
    lock: Lockfile,
    variants_for: &dyn Fn(&PackageId) -> Vec<BuildVariant>,
    abi: Option<&AbiProfile>,
    budget: Budget,
) -> Result<(Lockfile, Vec<SelectedVariant>), Box<dyn Error>> {
    search_unfrozen(
        root,
        registries,
        lock,
        variants_for,
        abi,
        budget,
        &BTreeSet::new(),
    )
    .map(|(lock, variants, _)| (lock, variants))
}

pub struct AutoHybrid {
    pub lock: Lockfile,
    pub variants: Vec<SelectedVariant>,
    pub proven: bool,
}

pub fn auto_hybrid(
    request: &ResolveRequest,
    registries: &Registries,
    variants_for: &dyn Fn(&PackageId) -> Vec<BuildVariant>,
    abi: Option<&AbiProfile>,
    budget: Budget,
    (seed, mut prepared): (Lockfile, PreparedExact<'_>),
    mut checkpoint: impl FnMut(&Lockfile, &[SelectedVariant]) -> Result<(), Box<dyn Error>>,
) -> Result<AutoHybrid, Box<dyn Error>> {
    let [root] = request.roots.as_slice() else {
        return Err("hybrid requires one root".into());
    };
    let partial_budget = budget.seconds as f64 * 0.25;
    let mut partial_remaining = partial_budget;
    let exact = ExactSolver {
        abis: abi.map_or(&[], std::slice::from_ref),
        variants: &|_, id| variants_for(id),
    };
    let started = Instant::now();
    let profile = std::env::var_os("BOBA_BENCH_PROFILE").is_some();
    let subset = exact.solve_prepared_subset(&mut prepared, &seed, |releases, edges| {
        let estimate = 1e-4
            + 8e-6 * releases as f64
            + 7e-6 * edges as f64
            + 0.23 * (releases as f64 / 2000.0).powf(1.5);
        if estimate > partial_remaining {
            return false;
        }
        partial_remaining -= estimate;
        true
    })?;
    let (seed, frozen, fixed_variants) = if let Some(subset) = subset {
        if profile {
            eprintln!(
                "partial exact {:.6}s frozen {}",
                started.elapsed().as_secs_f64(),
                subset.frozen.len()
            );
        }
        if subset.lock.packages.len() == subset.variants.len() + 1 {
            return Ok(AutoHybrid {
                lock: subset.lock,
                variants: subset.variants,
                proven: true,
            });
        }
        (subset.lock, subset.frozen, subset.variants)
    } else {
        (seed, BTreeSet::new(), Vec::new())
    };
    let deadline = budget
        .started
        .checked_add(Duration::from_secs(budget.seconds))
        .ok_or("invalid optimization deadline")?;
    let remaining_estimate = exact
        .remaining_features(&prepared)
        .map(|features| exact_estimate(&features));
    drop(prepared);
    let (lock, mut variants, remaining_units) =
        search_unfrozen(root, registries, seed, variants_for, abi, budget, &frozen)?;
    variants.retain(|variant| !frozen.contains(&variant.package.key()));
    variants.extend(fixed_variants.iter().cloned());
    let refine = remaining_units
        .zip(remaining_estimate)
        .is_some_and(|(units, estimate)| {
            let allowance = refinement_allowance(units, partial_budget - partial_remaining);
            if profile {
                eprintln!("refinement estimate {estimate:.3}s vs {allowance:.3}s allowance");
            }
            estimate <= allowance
        });
    if refine && Instant::now() < deadline {
        checkpoint(&lock, &variants)?;
        let phase = Instant::now();
        let refined = exact
            .prepare(request, registries)
            .and_then(|prepared| exact.refine_prepared(prepared, &lock, &frozen));
        if profile {
            eprintln!(
                "exact refinement {:.6}s ({})",
                phase.elapsed().as_secs_f64(),
                match &refined {
                    Ok(Some(_)) => "improved",
                    Ok(None) => "unchanged",
                    Err(_) => "failed",
                }
            );
        }
        if let Ok(Some(mut refined)) = refined {
            if Instant::now() < deadline {
                refined.variants.extend(fixed_variants);
                return Ok(AutoHybrid {
                    lock: refined.lock,
                    variants: refined.variants,
                    proven: true,
                });
            }
        }
    }
    Ok(AutoHybrid {
        lock,
        variants,
        proven: false,
    })
}

type SearchResult = (Lockfile, Vec<SelectedVariant>, Option<u64>);

fn search_unfrozen(
    root: &ResolveRoot,
    registries: &Registries,
    mut lock: Lockfile,
    variants_for: &dyn Fn(&PackageId) -> Vec<BuildVariant>,
    abi: Option<&AbiProfile>,
    budget: Budget,
    frozen: &BTreeSet<PackageKey>,
) -> Result<SearchResult, Box<dyn Error>> {
    let prepare = Instant::now();
    let profile = std::env::var_os("BOBA_BENCH_PROFILE").is_some();
    let duration = Duration::from_secs(budget.seconds);
    // Budget for reconstructing and serializing the full lock outside the last round.
    let reserve = Duration::from_millis(250).min(duration / 10);
    let deadline = budget
        .started
        .checked_add(duration - reserve)
        .ok_or("invalid LNS wall budget")?;
    let deterministic = budget.deterministic;
    let [target] = root.targets.as_slice() else {
        return Err("hybrid requires one target".into());
    };
    if abi.is_some_and(|abi| &abi.target != target) || root.dependencies.iter().any(unsupported) {
        return Err(
            "hybrid requires one target and unconditional, feature-free dependencies".into(),
        );
    }
    let mut incumbent: Choices = lock
        .packages
        .iter()
        .filter(|p| p.source != root.package.source)
        .map(|p| {
            let package = PackageId {
                name: p.name.clone(),
                version: p.version.clone(),
                source: p.source.clone(),
            };
            let variants = variants_for(&package);
            if abi.is_none() && variants.iter().any(|v| !v.cached_abis.is_empty()) {
                return Err("hybrid requires an ABI for ABI-aware variants".into());
            }
            let variant = match budget.strategy {
                Strategy::Random(_) => variants.into_iter().next(),
                _ => variants
                    .into_iter()
                    .min_by_key(|variant| (variant_cost(variant, abi), variant.options.clone())),
            }
            .ok_or("no build variant")?;
            Ok((p.name.clone(), (p.version.clone(), variant.options)))
        })
        .collect::<Result<_, Box<dyn Error>>>()?;
    if incumbent.len() != lock.packages.len().saturating_sub(1) {
        return Err("ambiguous package names in hybrid lock".into());
    }
    let mut miss = if let Strategy::Lp(lp) = &budget.strategy {
        let cost = lock
            .packages
            .iter()
            .filter(|p| p.source != root.package.source)
            .map(|p| {
                let id = PackageId {
                    name: p.name.clone(),
                    version: p.version.clone(),
                    source: p.source.clone(),
                };
                variants_for(&id)
                    .iter()
                    .map(|v| variant_cost(v, abi).0)
                    .min()
                    .ok_or("no build variant")
            })
            .sum::<Result<u64, _>>()?;
        if cost == lp.lower_bound && Instant::now() < deadline {
            return finish(lock, root, target, incumbent)
                .map(|(lock, variants)| (lock, variants, None));
        }
        cost
    } else {
        0
    };
    let sources: BTreeMap<_, _> = lock
        .packages
        .iter()
        .filter(|package| package.source != root.package.source)
        .map(|package| (&package.name, &package.source))
        .collect();
    if root
        .dependencies
        .iter()
        .any(|dep| sources.get(&dep.name) != Some(&&dep.source))
    {
        return Err("hybrid seed omitted a root dependency".into());
    }
    let mut releases = Releases::new();
    let mut parents = BTreeMap::<_, BTreeSet<_>>::new();
    let mut neighbors = BTreeMap::<_, BTreeSet<_>>::new();
    let finish = |lock, incumbent| {
        finish(lock, root, target, incumbent).map(|(lock, variants)| (lock, variants, None))
    };
    for p in &lock.packages {
        if Instant::now() >= deadline {
            return if deterministic {
                Err("hybrid safety deadline exceeded".into())
            } else {
                finish(lock, incumbent)
            };
        }
        if p.source == root.package.source {
            continue;
        }
        let versions = registries
            .get(&p.source)
            .ok_or("missing hybrid registry")?
            .versions(&p.name)?;
        releases.insert(
            p.name.clone(),
            versions
                .into_iter()
                .map(|s| (s.id.version.clone(), s))
                .collect(),
        );
    }
    let mut pending: Vec<_> = root.dependencies.iter().collect();
    let mut reachable = BTreeSet::new();
    let mut seen_requirements = std::collections::HashSet::new();
    let mut root_reqs = BTreeMap::<_, Vec<_>>::new();
    for dep in &root.dependencies {
        root_reqs.entry(&dep.name).or_default().push(&dep.req);
    }
    while let Some(dep) = pending.pop() {
        if Instant::now() >= deadline {
            return if deterministic {
                Err("hybrid safety deadline exceeded".into())
            } else {
                finish(lock, incumbent)
            };
        }
        if (!frozen.is_empty()
            && frozen.contains(&PackageKey {
                name: dep.name.clone(),
                source: dep.source.clone(),
            }))
            || !seen_requirements.insert((&dep.name, &dep.req))
        {
            continue;
        }
        for s in releases[&dep.name].values() {
            if !dep.req.matches(&s.id.version)
                || root_reqs
                    .get(&dep.name)
                    .is_some_and(|reqs| reqs.iter().any(|req| !req.matches(&s.id.version)))
                || !reachable.insert(s.id.clone())
            {
                continue;
            }
            if !s.features.is_empty() {
                return Err("hybrid requires feature-free releases".into());
            }
            for dep in &s.dependencies {
                if sources.get(&dep.name) != Some(&&dep.source)
                    || dep.source != s.id.source
                    || unsupported(dep)
                {
                    return Err(
                        "hybrid requires a fixed package set and source-local dependencies".into(),
                    );
                }
                parents
                    .entry(dep.name.clone())
                    .or_default()
                    .insert(s.id.name.clone());
                neighbors
                    .entry(s.id.name.clone())
                    .or_default()
                    .insert(dep.name.clone());
                neighbors
                    .entry(dep.name.clone())
                    .or_default()
                    .insert(s.id.name.clone());
                pending.push(dep);
            }
        }
    }

    let models: BTreeMap<_, _> = releases
        .values()
        .flat_map(BTreeMap::values)
        .map(|summary| (summary.id.clone(), variants_for(&summary.id)))
        .collect();
    let sizes: BTreeMap<_, _> = releases
        .iter()
        .map(|(name, versions)| {
            let boundary = parents.get(name).into_iter().flatten().map(|parent| {
                releases[parent]
                    .values()
                    .map(|release| release.dependencies.len() as u64)
                    .max()
                    .unwrap_or(0)
            });
            let size = NeighborhoodSize {
                variables: versions.len() as u64,
                edges: versions
                    .values()
                    .map(|s| s.dependencies.len() as u64)
                    .sum::<u64>()
                    + boundary.sum::<u64>(),
            };
            (name.clone(), size)
        })
        .collect();
    let mut order: Vec<_> = incumbent
        .keys()
        .filter(|&name| {
            frozen.is_empty()
                || !frozen.contains(&PackageKey {
                    name: name.clone(),
                    source: (*sources[name]).clone(),
                })
        })
        .cloned()
        .collect();
    let frozen_names: BTreeSet<_> = frozen.iter().map(|key| &key.name).collect();
    let mut strategy = budget.strategy;
    let cheapest: BTreeMap<_, _> = if matches!(strategy, Strategy::Core) {
        releases
            .iter()
            .filter_map(|(name, versions)| {
                versions
                    .values()
                    .filter(|s| reachable.contains(&s.id))
                    .filter_map(|s| {
                        models[&s.id]
                            .iter()
                            .map(|v| variant_cost(v, abi).0)
                            .min()
                            .map(|cost| (cost, Reverse(&s.id.version), s))
                    })
                    .min_by_key(|(cost, version, _)| (*cost, *version))
                    .map(|(cost, _, summary)| (name.clone(), (cost, summary)))
            })
            .collect()
    } else {
        BTreeMap::new()
    };
    let mut attempted = BTreeSet::new();
    let mut changed = false;
    let mut work_left =
        if deterministic && matches!(strategy, Strategy::Core | Strategy::CostGuided) {
            neighborhood_work_budget(
                budget.seconds,
                models.len() as u64,
                root.dependencies.len() as u64,
                matches!(strategy, Strategy::Core),
            )
        } else {
            budget.seconds.saturating_mul(180_000)
        };
    let unscaled_budget = work_left;
    if !frozen.is_empty() {
        work_left = work_left.saturating_mul(order.len() as u64) / incumbent.len().max(1) as u64;
    }
    let search_budget = work_left;
    let root_dependencies = index_root_dependencies(root);
    if profile {
        eprintln!("neighborhood setup {:.6}s", prepare.elapsed().as_secs_f64());
        eprintln!("neighborhood work budget {work_left}");
    }
    let mut remaining_units = None;
    'search: loop {
        if Instant::now() >= deadline {
            if deterministic {
                return Err("hybrid safety deadline exceeded".into());
            }
            break;
        }
        match &mut strategy {
            Strategy::Random(random) => {
                for i in (1..order.len()).rev() {
                    *random = random
                        .wrapping_mul(6364136223846793005)
                        .wrapping_add(1442695040888963407);
                    order.swap(i, ((*random >> 32) as usize) % (i + 1));
                }
            }
            _ => {
                let costs = order
                    .iter()
                    .map(|name| {
                        Ok((
                            name.clone(),
                            score(
                                std::iter::once((name, &incumbent[name])),
                                &releases,
                                &models,
                                abi,
                            )?
                            .0
                            .saturating_sub(cheapest.get(name).map_or(0, |&(cost, _)| cost)),
                        ))
                    })
                    .collect::<Result<BTreeMap<_, _>, Box<dyn Error>>>()?;
                rank_centers(&mut order, &costs);
            }
        }
        let mut improved = false;
        for center in &order {
            if Instant::now() >= deadline {
                if deterministic {
                    return Err("hybrid safety deadline exceeded".into());
                }
                break 'search;
            }
            let (free, work) = match strategy {
                Strategy::Random(_) => {
                    let mut free = BTreeSet::new();
                    let mut pending = VecDeque::from([center]);
                    while let Some(name) = pending.pop_front() {
                        if free.insert(name.clone()) {
                            if free.len() == 16 {
                                break;
                            }
                            pending.extend(neighbors.get(name).into_iter().flatten());
                        }
                    }
                    (free, 0)
                }
                Strategy::CostGuided | Strategy::Core | Strategy::Lp(_) => {
                    let (free, work) = if deterministic {
                        match strategy {
                            Strategy::Core => {
                                let Some(&(lower, best)) = cheapest.get(center) else {
                                    continue;
                                };
                                let present = score(
                                    std::iter::once((center, &incumbent[center])),
                                    &releases,
                                    &models,
                                    abi,
                                )?
                                .0;
                                if present <= lower {
                                    continue;
                                }
                                let Some(neighborhood) = blocker_neighborhood(
                                    best, &parents, &incumbent, &releases, &sizes,
                                ) else {
                                    continue;
                                };
                                neighborhood
                            }
                            Strategy::Lp(ref lp) => {
                                let versions = &releases[center];
                                let current = &versions[&incumbent[center].0];
                                let present = lp.weights.get(&current.id).copied().unwrap_or(0.0);
                                let Some(best) = versions
                                    .values()
                                    .filter(|release| {
                                        reachable.contains(&release.id)
                                            && lp
                                                .weights
                                                .get(&release.id)
                                                .is_some_and(|&weight| weight > present)
                                    })
                                    .max_by(|a, b| lp.weights[&a.id].total_cmp(&lp.weights[&b.id]))
                                else {
                                    continue;
                                };
                                let Some(neighborhood) = blocker_neighborhood(
                                    best, &parents, &incumbent, &releases, &sizes,
                                ) else {
                                    continue;
                                };
                                neighborhood
                            }
                            _ => bounded_neighborhood(center, &neighbors, &sizes),
                        }
                    } else {
                        (direct_neighborhood(center, &neighbors), 0)
                    };
                    if free.is_empty() || !attempted.insert(free.clone()) {
                        continue;
                    }
                    if free.iter().any(|name| frozen_names.contains(name)) {
                        continue;
                    }
                    (free, work)
                }
            };
            let Some(remaining) = work_left.checked_sub(work) else {
                break 'search;
            };
            work_left = remaining;
            let round = Instant::now();
            let (request, registry) = project(
                root,
                &root_dependencies,
                &releases,
                &parents,
                &incumbent,
                &free,
                &reachable,
            )?;
            let entries: BTreeMap<_, _> = free
                .iter()
                .flat_map(|name| releases[name].values())
                .map(|summary| (summary.id.clone(), models[&summary.id].clone()))
                .collect();
            let worker_abi = abi.cloned();
            let (tx, rx) = mpsc::sync_channel(1);
            let source = releases[center][&incumbent[center].0].id.source.clone();
            let required = free
                .iter()
                .map(|name| releases[name][&incumbent[name].0].id.key())
                .collect::<BTreeSet<PackageKey>>();
            thread::spawn(move || {
                let registries: Registries = BTreeMap::from([(source, Box::new(registry) as _)]);
                let result = ExactSolver {
                    abis: worker_abi.as_slice(),
                    variants: &|_, id| entries[id].clone(),
                }
                .solve_requiring(&request, &registries, &required)
                .map(|(_, variants)| variants);
                let _ = tx.send(result);
            });
            let variants = match rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                Ok(Ok(variants)) if Instant::now() < deadline => variants,
                Ok(Err(error)) => {
                    if deterministic {
                        return Err(error.into());
                    }
                    eprintln!("LNS neighborhood failed; retaining the incumbent: {error}");
                    break 'search;
                }
                Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) if deterministic => {
                    return Err("hybrid safety deadline exceeded".into());
                }
                Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => break 'search,
                Err(mpsc::RecvTimeoutError::Disconnected) if deterministic => {
                    return Err("hybrid solver worker stopped".into());
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break 'search,
            };
            if profile {
                eprintln!(
                    "neighborhood {} {work} {:.6}s",
                    free.len(),
                    round.elapsed().as_secs_f64()
                );
            }
            let candidate = choices(variants);
            if candidate.keys().ne(free.iter()) {
                return Err("exact neighborhood omitted a freed package".into());
            }
            let before = score(
                free.iter().map(|name| (name, &incumbent[name])),
                &releases,
                &models,
                abi,
            )?;
            let after = score(candidate.iter(), &releases, &models, abi)?;
            if after < before {
                incumbent.extend(candidate);
                improved = true;
                changed = true;
                if let Strategy::Lp(lp) = &strategy {
                    miss -= before.0 - after.0;
                    if miss == lp.lower_bound {
                        break 'search;
                    }
                }
            }
        }
        if !improved {
            if work_left > 0 {
                remaining_units = Some(unscaled_budget - (search_budget - work_left));
            }
            break;
        }
    }
    if changed {
        apply(&mut lock, root, &releases, &incumbent, frozen)?;
        if lock.graph_for(target)?.packages.len() != lock.packages.len() {
            return Err("hybrid candidate changed the reachable package set".into());
        }
    }
    finish(lock, incumbent).map(|(lock, variants, _)| (lock, variants, remaining_units))
}

fn unsupported(dep: &DependencySpec) -> bool {
    dep.optional || dep.cfg.is_some() || !dep.features.is_empty()
}

fn refinement_allowance(remaining_units: u64, partial_exact_seconds: f64) -> f64 {
    let blocker_seconds = remaining_units as f64 / (1_000 * BLOCKER_UNITS_PER_MS) as f64;
    (blocker_seconds - partial_exact_seconds).max(0.0) * EXACT_BUDGET_FRACTION
}

fn neighborhood_work_budget(
    seconds: u64,
    releases: u64,
    root_dependencies: u64,
    blocker: bool,
) -> u64 {
    let setup_and_reserve_ms = 750
        + releases
            .saturating_mul(40)
            .saturating_add(root_dependencies.saturating_mul(50))
            / 1_000;
    let available_ms = seconds
        .saturating_mul(1_000)
        .saturating_sub(setup_and_reserve_ms);
    if blocker {
        available_ms.saturating_mul(BLOCKER_UNITS_PER_MS)
    } else {
        available_ms
            .saturating_mul(320)
            .min(seconds.saturating_mul(180_000))
    }
}

fn index_root_dependencies(root: &ResolveRoot) -> BTreeMap<&PackageName, Vec<usize>> {
    let mut by_name = BTreeMap::<_, Vec<_>>::new();
    for (index, dep) in root.dependencies.iter().enumerate() {
        by_name.entry(&dep.name).or_default().push(index);
    }
    by_name
}

fn rank_centers(order: &mut [PackageName], costs: &BTreeMap<PackageName, u64>) {
    order.sort_by(|a, b| (Reverse(costs[a]), a).cmp(&(Reverse(costs[b]), b)));
}

fn direct_neighborhood(
    center: &PackageName,
    neighbors: &BTreeMap<PackageName, BTreeSet<PackageName>>,
) -> BTreeSet<PackageName> {
    std::iter::once(center)
        .chain(
            neighbors
                .get(center)
                .into_iter()
                .flatten()
                .filter(|name| *name != center),
        )
        .take(16)
        .cloned()
        .collect()
}

#[derive(Clone, Copy)]
struct NeighborhoodSize {
    variables: u64,
    edges: u64,
}

fn bounded_neighborhood(
    center: &PackageName,
    neighbors: &BTreeMap<PackageName, BTreeSet<PackageName>>,
    sizes: &BTreeMap<PackageName, NeighborhoodSize>,
) -> (BTreeSet<PackageName>, u64) {
    sized_neighborhood(center, neighbors.get(center).into_iter().flatten(), sizes)
}

fn blocker_neighborhood(
    best: &PackageSummary,
    parents: &BTreeMap<PackageName, BTreeSet<PackageName>>,
    incumbent: &Choices,
    releases: &Releases,
    sizes: &BTreeMap<PackageName, NeighborhoodSize>,
) -> Option<(BTreeSet<PackageName>, u64)> {
    let center = &best.id.name;
    let outgoing = best
        .dependencies
        .iter()
        .filter(|dep| !dep.req.matches(&incumbent[&dep.name].0))
        .map(|dep| &dep.name);
    let incoming = parents.get(center).into_iter().flatten().filter(|parent| {
        releases[*parent][&incumbent[*parent].0]
            .dependencies
            .iter()
            .any(|dep| dep.name == *center && !dep.req.matches(&best.id.version))
    });
    let blockers: BTreeSet<_> = outgoing.chain(incoming).collect();
    let (free, work) = sized_neighborhood(center, blockers.iter().copied(), sizes);
    (!free.is_empty() && blockers.iter().all(|name| free.contains(*name))).then_some((free, work))
}

fn sized_neighborhood<'a>(
    center: &'a PackageName,
    neighbors: impl IntoIterator<Item = &'a PackageName>,
    sizes: &BTreeMap<PackageName, NeighborhoodSize>,
) -> (BTreeSet<PackageName>, u64) {
    let mut free = BTreeSet::new();
    let (mut variables, mut edges) = (0, 0);
    for name in std::iter::once(center).chain(neighbors) {
        if free.contains(name) {
            continue;
        }
        let size = sizes[name];
        if variables + size.variables > 128 || edges + size.edges > 768 {
            if name == center {
                break;
            }
            continue;
        }
        variables += size.variables;
        edges += size.edges;
        free.insert(name.clone());
    }
    (free, 512 + variables * variables + 16 * edges)
}

fn project(
    root: &ResolveRoot,
    root_dependencies: &BTreeMap<&PackageName, Vec<usize>>,
    releases: &Releases,
    parents: &BTreeMap<PackageName, BTreeSet<PackageName>>,
    incumbent: &Choices,
    free: &BTreeSet<PackageName>,
    reachable: &BTreeSet<PackageId>,
) -> Result<(ResolveRequest, MemoryRegistry), Box<dyn Error>> {
    let mut registry = MemoryRegistry::new("LNS neighborhood");
    let mut indices: Vec<_> = free
        .iter()
        .filter_map(|name| root_dependencies.get(name))
        .flatten()
        .copied()
        .collect();
    indices.sort_unstable();
    let mut subroot = ResolveRoot {
        package: root.package.clone(),
        dependencies: indices
            .into_iter()
            .map(|i| root.dependencies[i].clone())
            .collect(),
        targets: root.targets.clone(),
    };
    for name in free {
        let source = releases[name][&incumbent[name].0].id.source.clone();
        let impossible = DependencySpec {
            name: name.clone(),
            source,
            cfg: None,
            req: "<0.0.0".parse()?,
            features: vec![],
            optional: false,
            default_features: false,
        };
        for parent in parents
            .get(name)
            .into_iter()
            .flatten()
            .filter(|p| !free.contains(*p))
        {
            let fixed = &releases[parent][&incumbent[parent].0];
            subroot.dependencies.extend(
                fixed
                    .dependencies
                    .iter()
                    .filter(|dep| dep.name == *name)
                    .cloned(),
            );
        }
        for s in releases[name].values() {
            let mut s = s.clone();
            let mut feasible = reachable.contains(&s.id);
            s.dependencies.retain(|dep| {
                if !feasible {
                    return false;
                }
                if free.contains(&dep.name) {
                    true
                } else {
                    feasible &= dep.req.matches(&incumbent[&dep.name].0);
                    false
                }
            });
            if !feasible {
                // Keep the impossible release in the ordering so ranks do not change.
                s.dependencies.push(impossible.clone());
            }
            s.checksum = Digest::of(b"");
            registry.add(s, Vec::new())?;
        }
    }
    Ok((
        ResolveRequest {
            roots: vec![subroot],
            locked: None,
            policy: VersionPolicy::Newest,
        },
        registry,
    ))
}

fn choices(variants: Vec<SelectedVariant>) -> Choices {
    variants
        .into_iter()
        .map(|v| (v.package.name, (v.package.version, v.options)))
        .collect()
}

fn score<'a>(
    choices: impl Iterator<Item = (&'a PackageName, &'a Choice)>,
    releases: &Releases,
    models: &BTreeMap<PackageId, Vec<BuildVariant>>,
    abi: Option<&AbiProfile>,
) -> Result<Score, Box<dyn Error>> {
    let mut total = (0, 0, 0);
    for (name, (version, variant)) in choices {
        let versions = &releases[name];
        let build = models[&versions[version].id]
            .iter()
            .find(|entry| &entry.options == variant)
            .ok_or("missing variant")?;
        let (miss, relaxed) = variant_cost(build, abi);
        total.0 += miss;
        total.1 += relaxed;
        total.2 += versions
            .range((
                std::ops::Bound::Excluded(version),
                std::ops::Bound::Unbounded,
            ))
            .count() as u64;
    }
    Ok(total)
}

fn variant_cost(build: &BuildVariant, abi: Option<&AbiProfile>) -> (u64, u64) {
    abi.and_then(|abi| build.cached_abi(abi).map(|hit| (0, u64::from(hit != abi))))
        .unwrap_or((u64::from(build.compile_cost), 0))
}

fn finish(
    lock: Lockfile,
    root: &ResolveRoot,
    target: &Target,
    mut incumbent: Choices,
) -> Result<(Lockfile, Vec<SelectedVariant>), Box<dyn Error>> {
    let variants = lock
        .packages
        .iter()
        .filter(|pkg| pkg.source != root.package.source)
        .map(|pkg| {
            let (version, options) = incumbent
                .remove(&pkg.name)
                .ok_or("missing incumbent package")?;
            Ok(SelectedVariant {
                target: target.clone(),
                package: PackageId {
                    source: pkg.source.clone(),
                    name: pkg.name.clone(),
                    version,
                },
                options,
            })
        })
        .collect::<Result<Vec<_>, Box<dyn Error>>>()?;
    Ok((lock, variants))
}

fn apply(
    lock: &mut Lockfile,
    root: &ResolveRoot,
    releases: &Releases,
    incumbent: &Choices,
    frozen: &BTreeSet<PackageKey>,
) -> Result<(), Box<dyn Error>> {
    for package in &mut lock.packages {
        if !frozen.is_empty()
            && frozen.contains(&PackageKey {
                name: package.name.clone(),
                source: package.source.clone(),
            })
        {
            continue;
        }
        let dependencies = if package.source == root.package.source {
            &root.dependencies
        } else {
            let version = &incumbent[&package.name].0;
            let summary = &releases[&package.name][version];
            package.version = version.clone();
            package.checksum = Some(summary.checksum);
            package.sha256.clone_from(&summary.sha256);
            package.download_url.clone_from(&summary.download_url);
            &summary.dependencies
        };
        package.dependencies = dependencies
            .iter()
            .map(|dep| {
                let version = &incumbent[&dep.name].0;
                if !dep.req.matches(version) {
                    return Err("LNS candidate violated a dependency");
                }
                Ok(LockedDependency {
                    name: dep.name.clone(),
                    source: dep.source.clone(),
                    version: version.clone(),
                    cfg: None,
                })
            })
            .collect::<Result<_, _>>()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead, BufReader, Write},
        net::{SocketAddr, TcpListener, TcpStream},
    };

    use boba_core::{Digest, SourceId, Target};
    use boba_registry::{Error as RegistryError, Registry};
    use boba_resolver::{PubGrubSolver, Solver};

    use super::*;

    #[test]
    fn neighborhood_work_reserves_time_for_large_release_catalogs() {
        assert_eq!(neighborhood_work_budget(5, 0, 0, false), 900_000);
        assert_eq!(neighborhood_work_budget(5, 32_000, 1, false), 900_000);
        assert_eq!(neighborhood_work_budget(5, 32_000, 3_778, false), 890_240);
        assert_eq!(neighborhood_work_budget(1, 32_000, 1, false), 0);
        assert_eq!(neighborhood_work_budget(0, 0, 0, false), 0);
        assert_eq!(neighborhood_work_budget(5, u64::MAX, u64::MAX, false), 0);
        assert_eq!(neighborhood_work_budget(5, 32_000, 1, true), 2_376_000);
        assert_eq!(neighborhood_work_budget(5, 32_000, 3_778, true), 2_225_600);
        assert_eq!(neighborhood_work_budget(5, u64::MAX, u64::MAX, true), 0);
    }

    #[test]
    fn refinement_uses_sixty_percent_after_charging_partial_exact() {
        let units = 4_000 * BLOCKER_UNITS_PER_MS;
        assert!((refinement_allowance(units, 1.5) - 1.5).abs() < f64::EPSILON);
        assert_eq!(refinement_allowance(units, 5.0), 0.0);
        assert_eq!(refinement_allowance(0, 0.0), 0.0);
    }

    #[test]
    fn fallback_seed_does_not_fetch_dependencies_of_unused_releases() {
        struct LoopbackRegistry {
            addr: SocketAddr,
            registry: MemoryRegistry,
        }

        impl Registry for LoopbackRegistry {
            fn name(&self) -> &str {
                self.registry.name()
            }

            fn can_prefetch_versions(&self) -> bool {
                false
            }

            fn versions(&self, name: &PackageName) -> Result<Vec<PackageSummary>, RegistryError> {
                let mut stream = TcpStream::connect(self.addr)?;
                stream.set_read_timeout(Some(Duration::from_secs(5)))?;
                writeln!(stream, "GET /index/{name}.toml HTTP/1.0\r\n\r")?;
                let mut status = String::new();
                BufReader::new(stream).read_line(&mut status)?;
                assert_eq!(status, "HTTP/1.0 200 OK\r\n");
                self.registry.versions(name)
            }

            fn fetch_source(
                &self,
                id: &PackageId,
                expected: &Digest,
                cas: &boba_cas::LocalCas,
            ) -> Result<Digest, RegistryError> {
                self.registry.fetch_source(id, expected, cas)
            }
        }

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut line = String::new();
                let mut reader = BufReader::new(&mut stream);
                reader.read_line(&mut line).unwrap();
                if line.is_empty() {
                    break;
                }
                requests.push(line);
                while {
                    line = String::new();
                    reader.read_line(&mut line).unwrap() > 0 && line != "\r\n"
                } {}
                stream
                    .write_all(b"HTTP/1.0 200 OK\r\nContent-Length: 0\r\n\r\n")
                    .unwrap();
            }
            requests
        });

        let source = SourceId::default_registry();
        let dependency = |name: &str| DependencySpec {
            name: name.parse().unwrap(),
            source: source.clone(),
            req: "*".parse().unwrap(),
            cfg: None,
            optional: false,
            features: Vec::new(),
            default_features: true,
        };
        let mut registry = MemoryRegistry::new("loopback");
        for (name, major, dependencies) in [
            ("app", 1, vec![dependency("unused")]),
            ("app", 2, vec![dependency("needed")]),
            ("needed", 1, Vec::new()),
        ] {
            registry
                .add(
                    PackageSummary {
                        id: PackageId {
                            name: name.parse().unwrap(),
                            source: source.clone(),
                            version: Version::new(major, 0, 0),
                        },
                        checksum: Digest::of(b""),
                        sha256: None,
                        download_url: None,
                        dependencies,
                        features: BTreeMap::new(),
                        build: Default::default(),
                        language: None,
                    },
                    Vec::new(),
                )
                .unwrap();
        }
        let request = ResolveRequest {
            roots: vec![ResolveRoot {
                package: PackageId {
                    name: "root".parse().unwrap(),
                    source: SourceId::path(".").unwrap(),
                    version: Version::new(1, 0, 0),
                },
                dependencies: vec![dependency("app")],
                targets: vec!["x86_64-linux-gnu".parse().unwrap()],
            }],
            policy: VersionPolicy::Newest,
            locked: None,
        };
        let registries =
            Registries::from([(source, Box::new(LoopbackRegistry { addr, registry }) as _)]);
        let seed = fallback_seed(&request, &registries);
        drop(TcpStream::connect(addr).unwrap());
        assert_eq!(
            server.join().unwrap(),
            [
                "GET /index/app.toml HTTP/1.0\r\n",
                "GET /index/needed.toml HTTP/1.0\r\n",
            ]
        );
        assert_eq!(seed.unwrap().packages.len(), 3);
    }

    #[test]
    fn guided_neighborhood_ranks_misses_and_stays_one_hop() {
        let [a, b, c, d] = ["a", "b", "c", "d"].map(|name| name.parse::<PackageName>().unwrap());
        let mut order = vec![d.clone(), c.clone(), b.clone(), a.clone()];
        let costs = BTreeMap::from([
            (a.clone(), 1),
            (b.clone(), 7),
            (c.clone(), 7),
            (d.clone(), 0),
        ]);
        rank_centers(&mut order, &costs);
        assert_eq!(order, [b.clone(), c.clone(), a.clone(), d.clone()]);
        let neighbors = BTreeMap::from([
            (b.clone(), BTreeSet::from([a.clone(), c.clone()])),
            (c.clone(), BTreeSet::from([b.clone(), d.clone()])),
        ]);
        assert_eq!(
            direct_neighborhood(&b, &neighbors),
            BTreeSet::from([a, b.clone(), c])
        );
        assert_eq!(direct_neighborhood(&d, &neighbors), BTreeSet::from([d]));
        let mut names = (0..25)
            .map(|i| format!("lib{i}").parse().unwrap())
            .collect::<BTreeSet<_>>();
        names.insert(b.clone());
        let capped = direct_neighborhood(&b, &BTreeMap::from([(b.clone(), names)]));
        assert_eq!(capped.len(), 16);
        assert!(capped.contains(&b));
        rank_centers(&mut [], &costs);
    }

    #[test]
    fn bounded_neighborhood_limits_variables_and_edges_not_members() {
        let [a, b, c, d] = ["a", "b", "c", "d"].map(|name| name.parse::<PackageName>().unwrap());
        let neighbors =
            BTreeMap::from([(a.clone(), BTreeSet::from([b.clone(), c.clone(), d.clone()]))]);
        let sizes = BTreeMap::from([
            (
                a.clone(),
                NeighborhoodSize {
                    variables: 8,
                    edges: 10,
                },
            ),
            (
                b.clone(),
                NeighborhoodSize {
                    variables: 121,
                    edges: 5,
                },
            ),
            (
                c.clone(),
                NeighborhoodSize {
                    variables: 1,
                    edges: 759,
                },
            ),
            (
                d.clone(),
                NeighborhoodSize {
                    variables: 1,
                    edges: 5,
                },
            ),
        ]);
        assert_eq!(
            bounded_neighborhood(&a, &neighbors, &sizes),
            (BTreeSet::from([a, d]), 833)
        );
        let sizes = BTreeMap::from([(
            b.clone(),
            NeighborhoodSize {
                variables: 1,
                edges: 769,
            },
        )]);
        assert!(
            bounded_neighborhood(&b, &BTreeMap::new(), &sizes)
                .0
                .is_empty()
        );
    }

    #[test]
    fn projection_keeps_both_boundary_directions_and_version_ranks() {
        let source = SourceId::default_registry();
        let a: PackageName = "a".parse().unwrap();
        let b: PackageName = "b".parse().unwrap();
        let c: PackageName = "c".parse().unwrap();
        let v1 = Version::new(1, 0, 0);
        let v2 = Version::new(2, 0, 0);
        let v3 = Version::new(3, 0, 0);
        let dep = |name: &PackageName, req: &str| DependencySpec {
            name: name.clone(),
            source: source.clone(),
            cfg: None,
            req: req.parse().unwrap(),
            features: vec![],
            optional: false,
            default_features: false,
        };
        let release = |name: &PackageName, version: &Version, dependencies| PackageSummary {
            id: PackageId {
                name: name.clone(),
                version: version.clone(),
                source: source.clone(),
            },
            checksum: Digest::of(b""),
            sha256: None,
            download_url: None,
            dependencies,
            features: BTreeMap::new(),
            build: Default::default(),
            language: None,
        };
        let root = ResolveRoot {
            package: PackageId {
                name: "root".parse().unwrap(),
                version: v1.clone(),
                source: SourceId::path(".").unwrap(),
            },
            dependencies: vec![dep(&b, ">=1"), dep(&a, "*"), dep(&b, "<=3")],
            targets: vec!["x86_64-linux-gnu".parse::<Target>().unwrap()],
        };
        let releases = BTreeMap::from([
            (
                a.clone(),
                BTreeMap::from([(v1.clone(), release(&a, &v1, vec![dep(&b, ">=2")]))]),
            ),
            (
                b.clone(),
                BTreeMap::from([
                    (v1.clone(), release(&b, &v1, vec![dep(&c, ">=1")])),
                    (v2.clone(), release(&b, &v2, vec![dep(&c, ">=1")])),
                    (v3.clone(), release(&b, &v3, vec![dep(&c, ">=2")])),
                ]),
            ),
            (
                c.clone(),
                BTreeMap::from([(v1.clone(), release(&c, &v1, vec![]))]),
            ),
        ]);
        let incumbent = Choices::from([
            (a.clone(), (v1.clone(), BTreeMap::new())),
            (b.clone(), (v2.clone(), BTreeMap::new())),
            (c.clone(), (v1.clone(), BTreeMap::new())),
        ]);
        let parents = BTreeMap::from([(b.clone(), BTreeSet::from([a.clone()]))]);
        let sizes = [&a, &b, &c]
            .into_iter()
            .map(|name| {
                (
                    name.clone(),
                    NeighborhoodSize {
                        variables: 1,
                        edges: 0,
                    },
                )
            })
            .collect::<BTreeMap<_, _>>();
        let blocker = |version: &Version, sizes: &BTreeMap<PackageName, NeighborhoodSize>| {
            blocker_neighborhood(
                &releases[&b][version],
                &parents,
                &incumbent,
                &releases,
                sizes,
            )
            .map(|(free, _)| free)
        };
        assert_eq!(blocker(&v1, &sizes), Some(BTreeSet::from([a, b.clone()])));
        assert_eq!(blocker(&v2, &sizes), Some(BTreeSet::from([b.clone()])));
        assert_eq!(
            blocker(&v3, &sizes),
            Some(BTreeSet::from([b.clone(), c.clone()]))
        );
        let mut oversized = sizes;
        oversized.get_mut(&c).unwrap().variables = 128;
        assert_eq!(blocker(&v3, &oversized), None);
        let reachable = releases
            .values()
            .flat_map(BTreeMap::values)
            .map(|s| s.id.clone())
            .collect();
        let (empty, _) = project(
            &root,
            &index_root_dependencies(&root),
            &releases,
            &parents,
            &incumbent,
            &BTreeSet::new(),
            &reachable,
        )
        .unwrap();
        assert!(empty.roots[0].dependencies.is_empty());

        let (request, registry) = project(
            &root,
            &index_root_dependencies(&root),
            &releases,
            &parents,
            &incumbent,
            &BTreeSet::from([b.clone()]),
            &reachable,
        )
        .unwrap();
        use boba_registry::Registry;
        let releases = registry.versions(&b).unwrap();
        assert_eq!(releases.len(), 3);
        assert_eq!(
            &request.roots[0].dependencies[..2],
            &[root.dependencies[0].clone(), root.dependencies[2].clone()]
        );
        assert!(
            request.roots[0]
                .dependencies
                .iter()
                .any(|dep| !dep.req.matches(&v1))
        );
        assert!(releases[1].dependencies.is_empty());
        assert!(releases[2].dependencies.iter().all(|dep| {
            ![v1.clone(), v2.clone(), v3.clone()]
                .iter()
                .any(|version| dep.req.matches(version))
        }));
        let registries: Registries = BTreeMap::from([(source.clone(), Box::new(registry) as _)]);
        let lock = PubGrubSolver.solve(&request, &registries).unwrap();
        assert_eq!(
            lock.packages.iter().find(|p| p.name == b).unwrap().version,
            v2
        );
        let mut impossible = request;
        impossible.roots[0].dependencies.push(dep(&b, ">=3"));
        assert!(matches!(
            PubGrubSolver.solve(&impossible, &registries),
            Err(boba_resolver::Error::Conflict(_))
        ));
    }
}
