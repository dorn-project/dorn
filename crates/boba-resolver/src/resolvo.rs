use std::{
    collections::{BTreeMap, HashMap, HashSet},
    time::Duration,
    time::Instant,
};

use ::resolvo::utils::{Pool, VersionSet};
use ::resolvo::{
    Candidates, Condition, ConditionId, ConditionalRequirement, Dependencies, DependencyProvider,
    HintDependenciesAvailable, Interner, KnownDependencies, NameId, Problem, SolvableId,
    Solver as CdclSolver, SolverCache, StringId, UnsolvableOrCancelled, VersionSetId,
    VersionSetUnionId,
};
use boba_core::{PackageSummary, VersionReq};

use super::{BTreeSet, DependencySpec, Error, Lockfile, PackageKey, Registries, ResolveRequest};
use super::{Provider, Reverse, Selection, Solver, Version, active, dep_key, fmt, solve};

pub struct ResolvoSolver;

#[derive(Default)]
pub struct ResolvoStats {
    pub encoding: Duration,
    pub solving: Duration,
    pub releases: usize,
    pub requirements: usize,
}

#[derive(Clone, Eq, Hash, PartialEq)]
struct Range(VersionReq);

impl VersionSet for Range {
    type V = Version;
}

impl fmt::Display for Range {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Default)]
struct CdclProvider {
    pool: Pool<Range, PackageKey>,
    candidates: HashMap<NameId, Vec<SolvableId>>,
    requirements: HashMap<SolvableId, Vec<ConditionalRequirement>>,
    favored: HashMap<NameId, SolvableId>,
}

impl CdclProvider {
    fn requirement(&self, dep: &DependencySpec) -> Result<ConditionalRequirement, Error> {
        if !dep.features.is_empty() {
            return Err(Error::Unimplemented("Resolvo resolution with features"));
        }
        let name = self.pool.intern_package_name(dep_key(dep));
        Ok(self
            .pool
            .intern_version_set(name, Range(dep.req.clone()))
            .into())
    }
}

impl Interner for CdclProvider {
    type NameId = NameId;
    type SolvableId = SolvableId;

    fn display_solvable(&self, id: SolvableId) -> impl fmt::Display + '_ {
        let solvable = self.pool.resolve_solvable(id);
        format!("{}@{}", self.display_name(solvable.name), solvable.record)
    }

    fn display_name(&self, id: NameId) -> impl fmt::Display + '_ {
        let key = self.pool.resolve_package_name(id);
        format!("{} ({})", key.name, key.source)
    }

    fn display_version_set(&self, id: VersionSetId) -> impl fmt::Display + '_ {
        self.pool.resolve_version_set(id)
    }

    fn display_string(&self, id: StringId) -> impl fmt::Display + '_ {
        self.pool.resolve_string(id)
    }

    fn version_set_name(&self, id: VersionSetId) -> NameId {
        self.pool.resolve_version_set_package_name(id)
    }

    fn solvable_name(&self, id: SolvableId) -> NameId {
        self.pool.resolve_solvable(id).name
    }

    fn version_sets_in_union(&self, id: VersionSetUnionId) -> impl Iterator<Item = VersionSetId> {
        self.pool.resolve_version_set_union(id)
    }

    fn resolve_condition(&self, id: ConditionId) -> Condition {
        self.pool.resolve_condition(id).clone()
    }
}

impl DependencyProvider for CdclProvider {
    async fn filter_candidates(
        &self,
        candidates: &[SolvableId],
        set: VersionSetId,
        inverse: bool,
    ) -> Vec<SolvableId> {
        let range = self.pool.resolve_version_set(set);
        candidates
            .iter()
            .copied()
            .filter(|&id| range.0.matches(&self.pool.resolve_solvable(id).record) != inverse)
            .collect()
    }

    async fn get_candidates(&self, name: NameId) -> Option<Candidates> {
        Some(Candidates {
            candidates: self.candidates.get(&name)?.clone(),
            favored: self.favored.get(&name).copied(),
            hint_dependencies_available: HintDependenciesAvailable::All,
            ..Candidates::default()
        })
    }

    async fn sort_candidates(&self, _: &SolverCache<Self>, candidates: &mut [SolvableId]) {
        candidates.sort_unstable_by_key(|&id| Reverse(&self.pool.resolve_solvable(id).record));
    }

    async fn get_dependencies(&self, id: SolvableId) -> Dependencies {
        Dependencies::Known(KnownDependencies {
            requirements: self.requirements[&id].clone(),
            constrains: Vec::new(),
        })
    }
}

impl Solver for ResolvoSolver {
    fn name(&self) -> &'static str {
        "resolvo"
    }

    fn solve(&self, req: &ResolveRequest, registries: &Registries) -> Result<Lockfile, Error> {
        self.solve_with_stats(req, registries).map(|(lock, _)| lock)
    }
}

impl ResolvoSolver {
    /// Newest-first feasibility seed for feature-free dependency resolution.
    pub fn solve_with_stats(
        &self,
        req: &ResolveRequest,
        registries: &Registries,
    ) -> Result<(Lockfile, ResolvoStats), Error> {
        self.solve_preferring(req, registries, &BTreeMap::new())
    }

    pub fn solve_preferring(
        &self,
        req: &ResolveRequest,
        registries: &Registries,
        preferred: &BTreeMap<PackageKey, Version>,
    ) -> Result<(Lockfile, ResolvoStats), Error> {
        self.solve_checked(req, registries, preferred, |_| Ok(()))
    }

    pub fn solve_validating(
        &self,
        req: &ResolveRequest,
        registries: &Registries,
        validate: impl FnMut(&PackageSummary) -> Result<(), Error>,
    ) -> Result<(Lockfile, ResolvoStats), Error> {
        self.solve_checked(req, registries, &BTreeMap::new(), validate)
    }

    fn solve_checked(
        &self,
        req: &ResolveRequest,
        registries: &Registries,
        preferred: &BTreeMap<PackageKey, Version>,
        mut validate: impl FnMut(&PackageSummary) -> Result<(), Error>,
    ) -> Result<(Lockfile, ResolvoStats), Error> {
        let mut stats = ResolvoStats::default();
        let lock = solve(req, registries, |provider| {
            let selected = select(provider, preferred, &mut stats)?;
            for (key, version) in &selected {
                provider.catalog.with_versions(key, |versions| {
                    let summary = versions
                        .get(version)
                        .ok_or(Error::Request("solver selected an unindexed version"))?;
                    validate(summary)
                })??;
            }
            Ok(Some(selected))
        })?;
        Ok((lock, stats))
    }
}

fn select(
    provider: &Provider<'_>,
    preferred: &BTreeMap<PackageKey, Version>,
    stats: &mut ResolvoStats,
) -> Result<Selection, Error> {
    let start = Instant::now();
    let mut cdcl = CdclProvider::default();
    let roots: Vec<_> = provider
        .roots
        .iter()
        .flat_map(|root| active(&root.dependencies, provider.target))
        .filter(|dep| !dep.optional)
        .collect();
    let requirements = roots
        .iter()
        .map(|dep| cdcl.requirement(dep))
        .collect::<Result<Vec<_>, _>>()?;
    stats.requirements += requirements.len();
    let mut pending: Vec<_> = roots.iter().map(|&dep| dep.clone()).collect();
    let mut visited = BTreeSet::new();
    let mut seen_requirements = HashSet::new();
    let mut root_reqs = HashMap::<_, Vec<_>>::new();
    for root in roots {
        root_reqs.entry(dep_key(root)).or_default().push(&root.req);
    }
    while let Some(dep) = pending.pop() {
        let key = dep_key(&dep);
        if !seen_requirements.insert((key.clone(), dep.req.clone())) {
            continue;
        }
        let name = cdcl.pool.intern_package_name(key.clone());
        cdcl.candidates.entry(name).or_default();
        provider.catalog.with_versions(&key, |versions| {
            for summary in versions.values() {
                if !dep.req.matches(&summary.id.version)
                    || root_reqs.get(&key).is_some_and(|reqs| {
                        reqs.iter().any(|req| !req.matches(&summary.id.version))
                    })
                    || !visited.insert(summary.id.clone())
                {
                    continue;
                }
                if !summary.features.is_empty() {
                    return Err(Error::Unimplemented("Resolvo resolution with features"));
                }
                let id = cdcl.pool.intern_solvable(name, summary.id.version.clone());
                if preferred.get(&key) == Some(&summary.id.version) {
                    cdcl.favored.insert(name, id);
                }
                let mut requirements = Vec::new();
                for dep in
                    active(&summary.dependencies, provider.target).filter(|dep| !dep.optional)
                {
                    pending.push(dep.clone());
                    requirements.push(cdcl.requirement(dep)?);
                }
                stats.releases += 1;
                stats.requirements += requirements.len();
                cdcl.candidates.entry(name).or_default().push(id);
                cdcl.requirements.insert(id, requirements);
            }
            Ok(())
        })??;
    }
    let problem = Problem::new().requirements(requirements);
    let mut solver = CdclSolver::new(cdcl);
    stats.encoding += start.elapsed();
    let start = Instant::now();
    let selected = solver.solve(problem).map_err(|error| match error {
        UnsolvableOrCancelled::Unsolvable(conflict) => {
            Error::Conflict(conflict.display_user_friendly(&solver).to_string())
        }
        UnsolvableOrCancelled::Cancelled(_) => Error::Request("Resolvo was cancelled"),
    })?;
    stats.solving += start.elapsed();
    let pool = &solver.provider().pool;
    Ok(selected
        .into_iter()
        .map(|id| {
            let record = pool.resolve_solvable(id);
            (
                pool.resolve_package_name(record.name).clone(),
                record.record.clone(),
            )
        })
        .collect())
}
