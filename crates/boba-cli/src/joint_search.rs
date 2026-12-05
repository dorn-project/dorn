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
    DependencySpec, Digest, PackageId, PackageKey, PackageName, PackageSummary, Version,
};
use boba_lockfile::{LockedDependency, Lockfile};
use boba_registry::MemoryRegistry;
use boba_resolver::{
    BuildVariant, ExactSolver, ModelFeatures, Registries, ResolveRequest, ResolveRoot,
    ResolvoSolver, SelectedVariant, Solver, VersionPolicy,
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
}

type Choice = (Version, BTreeMap<String, String>);
type Choices = BTreeMap<PackageName, Choice>;
type Releases = BTreeMap<PackageName, BTreeMap<Version, PackageSummary>>;
type Score = (u64, u64, u64);

pub fn auto_choice(features: &ModelFeatures, seconds: u64) -> (bool, String) {
    let density = features.edges as f64 / features.candidates.max(1) as f64;
    let spread = f64::from(features.cost_spread);
    let largest = features.component_variables.last().copied().unwrap_or(0);
    // Serial ExactSolver: about 0.36 s at 2000 variables and 7.4 s at 8000.
    // Fit only the size term from those points; density and dispersion are conservative modifiers.
    let coefficient = 0.34 * density.clamp(0.25, 3.0) * (0.6 + 0.4 * spread / (8.0 + spread));
    let estimate = 0.02
        + 7e-6 * features.candidates as f64
        + features
            .component_variables
            .iter()
            .map(|&variables| coefficient * (variables as f64 / 2000.0).powf(2.2))
            .sum::<f64>();
    let exact = estimate <= seconds as f64 * 0.6;
    let reason = format!(
        "auto: estimated exact {estimate:.3}s vs {:.3}s allowance; candidates={}, variables={}, edges/candidate={density:.2}, cost spread={}, components={}, largest component={largest} variables",
        seconds as f64 * 0.6,
        features.candidates,
        features.variables,
        features.cost_spread,
        features.component_variables.len(),
    );
    (exact, reason)
}

pub fn hybrid(
    request: &ResolveRequest,
    registries: &Registries,
    variants_for: &dyn Fn(&PackageId) -> Vec<BuildVariant>,
    abi: &AbiProfile,
    started: Instant,
    seconds: u64,
) -> Result<(Lockfile, Vec<SelectedVariant>), Box<dyn Error>> {
    let [root] = request.roots.as_slice() else {
        return Err("hybrid requires one root".into());
    };
    let seed = ResolvoSolver.solve(request, registries)?;
    search(
        root,
        registries,
        seed,
        variants_for,
        abi,
        Budget {
            started,
            seconds,
            strategy: Strategy::CostGuided,
            deterministic: true,
        },
    )
}

pub fn search(
    root: &ResolveRoot,
    registries: &Registries,
    mut lock: Lockfile,
    variants_for: &dyn Fn(&PackageId) -> Vec<BuildVariant>,
    abi: &AbiProfile,
    budget: Budget,
) -> Result<(Lockfile, Vec<SelectedVariant>), Box<dyn Error>> {
    let duration = Duration::from_secs(budget.seconds);
    // Budget for reconstructing and serializing the full lock outside the last round.
    let reserve = Duration::from_millis(250).min(duration / 10);
    let deadline = budget
        .started
        .checked_add(duration - reserve)
        .ok_or("invalid LNS wall budget")?;
    let work_limit = budget.seconds.saturating_mul(48);
    let deterministic = budget.deterministic;
    if root.targets.as_slice() != [abi.target.clone()] || root.dependencies.iter().any(unsupported)
    {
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
            let variant = match budget.strategy {
                Strategy::Random(_) => variants.into_iter().next(),
                Strategy::CostGuided => variants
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
    let finish = |lock, incumbent| finish(lock, root, abi, incumbent);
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
    while let Some(dep) = pending.pop() {
        if Instant::now() >= deadline {
            return if deterministic {
                Err("hybrid safety deadline exceeded".into())
            } else {
                finish(lock, incumbent)
            };
        }
        for s in releases[&dep.name].values() {
            if !dep.req.matches(&s.id.version)
                || root.dependencies.iter().any(|root_dep| {
                    root_dep.name == dep.name && !root_dep.req.matches(&s.id.version)
                })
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
    let mut order: Vec<_> = incumbent.keys().cloned().collect();
    let mut strategy = budget.strategy;
    let mut attempted = BTreeSet::new();
    let mut changed = false;
    let mut rounds = 0;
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
            Strategy::CostGuided => {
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
                            .0,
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
            let free = match strategy {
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
                    free
                }
                Strategy::CostGuided => {
                    let free = direct_neighborhood(center, &neighbors);
                    if !attempted.insert(free.clone()) {
                        continue;
                    }
                    free
                }
            };
            if deterministic && rounds == work_limit {
                break 'search;
            }
            rounds += 1;
            let (request, registry) =
                project(root, &releases, &parents, &incumbent, &free, &reachable)?;
            let entries: BTreeMap<_, _> = free
                .iter()
                .flat_map(|name| releases[name].values())
                .map(|summary| (summary.id.clone(), models[&summary.id].clone()))
                .collect();
            let worker_abi = abi.clone();
            let (tx, rx) = mpsc::sync_channel(1);
            let source = releases[center][&incumbent[center].0].id.source.clone();
            let required = free
                .iter()
                .map(|name| releases[name][&incumbent[name].0].id.key())
                .collect::<BTreeSet<PackageKey>>();
            thread::spawn(move || {
                let registries: Registries = BTreeMap::from([(source, Box::new(registry) as _)]);
                let result = ExactSolver {
                    abis: std::slice::from_ref(&worker_abi),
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
            if score(candidate.iter(), &releases, &models, abi)? < before {
                incumbent.extend(candidate);
                improved = true;
                changed = true;
            }
        }
        if !improved {
            break;
        }
    }
    if changed {
        apply(&mut lock, root, &releases, &incumbent)?;
        if lock.graph_for(&abi.target)?.packages.len() != lock.packages.len() {
            return Err("hybrid candidate changed the reachable package set".into());
        }
    }
    finish(lock, incumbent)
}

fn unsupported(dep: &DependencySpec) -> bool {
    dep.optional || dep.cfg.is_some() || !dep.features.is_empty()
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

fn project(
    root: &ResolveRoot,
    releases: &Releases,
    parents: &BTreeMap<PackageName, BTreeSet<PackageName>>,
    incumbent: &Choices,
    free: &BTreeSet<PackageName>,
    reachable: &BTreeSet<PackageId>,
) -> Result<(ResolveRequest, MemoryRegistry), Box<dyn Error>> {
    let mut registry = MemoryRegistry::new("LNS neighborhood");
    let mut subroot = root.clone();
    subroot.dependencies.retain(|dep| free.contains(&dep.name));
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
    abi: &AbiProfile,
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

fn variant_cost(build: &BuildVariant, abi: &AbiProfile) -> (u64, u64) {
    match build.cached_abi(abi) {
        Some(hit) => (0, u64::from(hit != abi)),
        None => (u64::from(build.compile_cost), 0),
    }
}

fn finish(
    lock: Lockfile,
    root: &ResolveRoot,
    abi: &AbiProfile,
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
                target: abi.target.clone(),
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
) -> Result<(), Box<dyn Error>> {
    for package in &mut lock.packages {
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
    use boba_core::{SourceId, Target};
    use boba_resolver::PubGrubSolver;

    use super::*;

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
            dependencies: vec![dep(&a, "*")],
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
            (c, (v1.clone(), BTreeMap::new())),
        ]);
        let parents = BTreeMap::from([(b.clone(), BTreeSet::from([a]))]);
        let reachable = releases
            .values()
            .flat_map(BTreeMap::values)
            .map(|s| s.id.clone())
            .collect();
        let (empty, _) = project(
            &root,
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
