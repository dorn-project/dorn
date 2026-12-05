//! Benchmark-only seeds and neighborhood policies.

use std::collections::VecDeque;

use boba_resolver::research::{MissRelaxation, miss_relaxation};

use super::*;

pub enum Strategy {
    Random(u64),
    CostGuided,
    Lp(MissRelaxation),
}

pub struct Search {
    strategy: Strategy,
    deterministic: bool,
    miss: u64,
}

impl Search {
    pub fn new(strategy: Strategy, deterministic: bool) -> Self {
        Self {
            strategy,
            deterministic,
            miss: 0,
        }
    }

    pub(super) fn deterministic(&self) -> bool {
        self.deterministic
    }

    pub(super) fn random(&self) -> bool {
        matches!(self.strategy, Strategy::Random(_))
    }

    pub(super) fn initial_bound(
        &mut self,
        lock: &Lockfile,
        root: &ResolveRoot,
        variants_for: &dyn Fn(&PackageId) -> Vec<BuildVariant>,
        abi: Option<&AbiProfile>,
    ) -> Result<bool, Box<dyn Error>> {
        let Strategy::Lp(lp) = &self.strategy else {
            return Ok(false);
        };
        self.miss = lock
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
        Ok(self.miss == lp.lower_bound)
    }

    pub(super) fn improved(&mut self, delta: u64) -> bool {
        let Strategy::Lp(lp) = &self.strategy else {
            return false;
        };
        self.miss -= delta;
        self.miss == lp.lower_bound
    }

    pub(super) fn work_budget(&self, seconds: u64, available_ms: u64) -> u64 {
        if matches!(self.strategy, Strategy::Lp(_)) {
            return blocker_work_budget(available_ms);
        }
        let limit = seconds.saturating_mul(180_000);
        if self.deterministic && matches!(self.strategy, Strategy::CostGuided) {
            available_ms.saturating_mul(320).min(limit)
        } else {
            limit
        }
    }

    pub(super) fn shuffle(&mut self, order: &mut [PackageName]) -> bool {
        let Strategy::Random(random) = &mut self.strategy else {
            return false;
        };
        for i in (1..order.len()).rev() {
            *random = random
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            order.swap(i, ((*random >> 32) as usize) % (i + 1));
        }
        true
    }

    pub(super) fn neighborhood(
        &self,
        center: &PackageName,
        neighbors: &BTreeMap<PackageName, BTreeSet<PackageName>>,
        sizes: &BTreeMap<PackageName, NeighborhoodSize>,
        (releases, incumbent, reachable): (&Releases, &Choices, &BTreeSet<PackageId>),
        blockers: impl FnOnce(&PackageSummary) -> Option<(BTreeSet<PackageName>, u64)>,
    ) -> Option<(BTreeSet<PackageName>, u64)> {
        match &self.strategy {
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
                Some((free, 0))
            }
            _ if !self.deterministic => Some((direct_neighborhood(center, neighbors), 0)),
            Strategy::CostGuided => Some(bounded_neighborhood(center, neighbors, sizes)),
            Strategy::Lp(lp) => {
                let versions = &releases[center];
                let current = &versions[&incumbent[center].0];
                let present = lp.weights.get(&current.id).copied().unwrap_or(0.0);
                let best = versions
                    .values()
                    .filter(|release| {
                        reachable.contains(&release.id)
                            && lp
                                .weights
                                .get(&release.id)
                                .is_some_and(|&weight| weight > present)
                    })
                    .max_by(|a, b| lp.weights[&a.id].total_cmp(&lp.weights[&b.id]))?;
                blockers(best)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lp_uses_the_blocker_work_allowance() {
        let lp = Search::new(Strategy::Lp(MissRelaxation::default()), true);
        for available_ms in [0, 2_782, u64::MAX] {
            assert_eq!(
                lp.work_budget(5, available_ms),
                blocker_work_budget(available_ms)
            );
        }
    }
}

pub fn search(
    root: &ResolveRoot,
    registries: &Registries,
    lock: Lockfile,
    variants_for: &dyn Fn(&PackageId) -> Vec<BuildVariant>,
    abi: Option<&AbiProfile>,
    budget: Budget,
    experiment: Search,
) -> Result<(Lockfile, Vec<SelectedVariant>), Box<dyn Error>> {
    search_unfrozen(
        root,
        registries,
        lock,
        variants_for,
        abi,
        (budget, Some(experiment)),
        &BTreeSet::new(),
    )
    .map(|(lock, variants, _)| (lock, variants))
}

pub(super) fn direct_neighborhood(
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

pub fn guided_hybrid(
    request: &ResolveRequest,
    registries: &Registries,
    variants_for: &dyn Fn(&PackageId) -> Vec<BuildVariant>,
    abi: Option<&AbiProfile>,
    budget: Budget,
    seed: Option<Lockfile>,
) -> Result<(Lockfile, Vec<SelectedVariant>), Box<dyn Error>> {
    let (root, seed) = hybrid_seed(request, registries, seed)?;
    search(
        root,
        registries,
        seed,
        variants_for,
        abi,
        budget,
        Search::new(Strategy::CostGuided, true),
    )
}

pub(super) fn bounded_neighborhood(
    center: &PackageName,
    neighbors: &BTreeMap<PackageName, BTreeSet<PackageName>>,
    sizes: &BTreeMap<PackageName, NeighborhoodSize>,
) -> (BTreeSet<PackageName>, u64) {
    sized_neighborhood(center, neighbors.get(center).into_iter().flatten(), sizes)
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
    let lp = miss_relaxation(
        &ExactSolver {
            abis: std::slice::from_ref(abi),
            variants: &|_, id| variants_for(id),
        },
        request,
        registries,
    )?;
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
