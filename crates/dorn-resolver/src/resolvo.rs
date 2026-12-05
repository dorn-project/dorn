use std::{
    any::Any,
    cell::{Cell, RefCell},
    collections::BTreeMap,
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
use dorn_core::{PackageSummary, VersionReq};

use super::{DependencySpec, Error, Lockfile, PackageKey, Registries, ResolveRequest};
use super::{Provider, Reverse, Selection, Solver, Version, active, dep_key, fmt, solve};

pub struct ResolvoSolver;

#[derive(Clone, Copy, Default)]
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

struct CdclProvider<'a, 'b> {
    pool: Pool<Range, PackageKey>,
    provider: &'a Provider<'b>,
    preferred: &'a BTreeMap<PackageKey, Version>,
    root_requirements: BTreeMap<PackageKey, Vec<&'a VersionReq>>,
    error: RefCell<Option<Error>>,
    stats: Cell<ResolvoStats>,
    eager: bool,
}

impl CdclProvider<'_, '_> {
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

    fn record<T>(&self, start: Instant, result: Result<T, Error>) -> Option<T> {
        let mut stats = self.stats.get();
        stats.encoding += start.elapsed();
        self.stats.set(stats);
        match result {
            Ok(value) => Some(value),
            Err(error) => {
                self.error.borrow_mut().get_or_insert(error);
                None
            }
        }
    }
}

impl Interner for CdclProvider<'_, '_> {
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

impl DependencyProvider for CdclProvider<'_, '_> {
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
        let start = Instant::now();
        let key = self.pool.resolve_package_name(name);
        let result = self.provider.catalog.with_versions(key, |versions| {
            let mut result = Candidates::default();
            if self.eager {
                result.hint_dependencies_available = HintDependenciesAvailable::All;
            }
            let mut local_dependencies = Vec::new();
            for (version, summary) in versions {
                if self
                    .root_requirements
                    .get(key)
                    .is_some_and(|reqs| reqs.iter().any(|req| !req.matches(version)))
                {
                    continue;
                }
                let id = self.pool.intern_solvable(name, version.clone());
                result.candidates.push(id);
                if self.preferred.get(key) == Some(version) {
                    result.favored = Some(id);
                }
                if !self.eager
                    && self.provider.catalog.registries[&key.source].can_prefetch_versions()
                    && active(&summary.dependencies, self.provider.target)
                        .filter(|dep| !dep.optional)
                        .all(|dep| {
                            self.provider
                                .catalog
                                .registries
                                .get(&dep.source)
                                .is_some_and(|registry| registry.can_prefetch_versions())
                        })
                {
                    local_dependencies.push(id);
                }
            }
            if !local_dependencies.is_empty() {
                result.hint_dependencies_available =
                    HintDependenciesAvailable::Some(local_dependencies);
            }
            let mut stats = self.stats.get();
            stats.releases += result.candidates.len();
            self.stats.set(stats);
            result
        });
        self.record(start, result)
    }

    async fn sort_candidates(&self, _: &SolverCache<Self>, candidates: &mut [SolvableId]) {
        candidates.sort_unstable_by_key(|&id| Reverse(&self.pool.resolve_solvable(id).record));
    }

    async fn get_dependencies(&self, id: SolvableId) -> Dependencies {
        let start = Instant::now();
        let solvable = self.pool.resolve_solvable(id);
        let key = self.pool.resolve_package_name(solvable.name);
        let result = self.provider.catalog.with_versions(key, |versions| {
            let summary = versions
                .get(&solvable.record)
                .ok_or(Error::Request("solver selected an unindexed version"))?;
            if !summary.features.is_empty() {
                return Err(Error::Unimplemented("Resolvo resolution with features"));
            }
            let requirements = active(&summary.dependencies, self.provider.target)
                .filter(|dep| !dep.optional)
                .map(|dep| self.requirement(dep))
                .collect::<Result<Vec<_>, _>>()?;
            let mut stats = self.stats.get();
            stats.requirements += requirements.len();
            self.stats.set(stats);
            Ok(Dependencies::Known(KnownDependencies {
                requirements,
                constrains: Vec::new(),
            }))
        });
        self.record(start, result.and_then(|deps| deps))
            .unwrap_or_else(|| Dependencies::Unknown(self.pool.intern_string("registry error")))
    }

    fn should_cancel_with_value(&self) -> Option<Box<dyn Any>> {
        self.error
            .borrow_mut()
            .take()
            .map(|error| Box::new(error) as _)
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
    let roots = || {
        provider
            .roots
            .iter()
            .flat_map(|root| active(&root.dependencies, provider.target))
            .filter(|dep| !dep.optional)
    };
    let mut root_requirements = BTreeMap::<_, Vec<_>>::new();
    for dep in roots() {
        root_requirements
            .entry(dep_key(dep))
            .or_default()
            .push(&dep.req);
    }
    let cdcl = CdclProvider {
        pool: Pool::default(),
        provider,
        preferred,
        root_requirements,
        error: RefCell::default(),
        stats: Cell::default(),
        eager: provider
            .catalog
            .registries
            .values()
            .all(|registry| registry.can_prefetch_versions()),
    };
    let requirements = roots()
        .map(|dep| cdcl.requirement(dep))
        .collect::<Result<Vec<_>, _>>()?;
    cdcl.stats.set(ResolvoStats {
        encoding: start.elapsed(),
        requirements: requirements.len(),
        ..ResolvoStats::default()
    });
    let problem = Problem::new().requirements(requirements);
    let mut solver = CdclSolver::new(cdcl);
    let result = solver.solve(problem);
    let provider = solver.provider();
    if let Some(error) = provider.error.borrow_mut().take() {
        return Err(error);
    }
    let selected = result.map_err(|error| match error {
        UnsolvableOrCancelled::Unsolvable(conflict) => {
            Error::Conflict(conflict.display_user_friendly(&solver).to_string())
        }
        UnsolvableOrCancelled::Cancelled(error) => error
            .downcast::<Error>()
            .map_or(Error::Request("Resolvo was cancelled"), |error| *error),
    })?;
    let measured = provider.stats.get();
    stats.encoding += measured.encoding;
    stats.solving += start.elapsed().saturating_sub(measured.encoding);
    stats.releases += measured.releases;
    stats.requirements += measured.requirements;
    let pool = &provider.pool;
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
