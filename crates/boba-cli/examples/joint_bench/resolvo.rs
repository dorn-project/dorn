use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap},
    error::Error,
    fmt, fs,
    time::Instant,
};

use boba_core::{PackageId, PackageName, Version};
use boba_lockfile::{FORMAT_VERSION, LockedDependency, LockedPackage, LockedRoot, Lockfile};
use boba_registry::{LocalRegistry, Registry};
use boba_resolver::ResolveRoot;
use resolvo::utils::{Pool, VersionSet};
use resolvo::{
    Candidates, Condition, ConditionId, ConditionalRequirement, Dependencies, DependencyProvider,
    HintDependenciesAvailable, Interner, KnownDependencies, NameId, Problem, SolvableId, Solver,
    SolverCache, StringId, UnsolvableOrCancelled, VersionSetId, VersionSetUnionId,
};
use serde::Deserialize;

#[derive(Clone, Deserialize, Eq, Hash, PartialEq)]
struct Bounds(Version, Option<Version>);

impl VersionSet for Bounds {
    type V = Version;
}

impl fmt::Display for Bounds {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, ">={}", self.0)?;
        if let Some(upper) = &self.1 {
            write!(f, ", <={upper}")?;
        }
        Ok(())
    }
}

type Requirements = BTreeMap<PackageName, Bounds>;
type Releases = BTreeMap<Version, Requirements>;
type Selection = BTreeMap<PackageName, Version>;

#[derive(Deserialize)]
struct Universe {
    roots: Requirements,
    packages: BTreeMap<PackageName, Releases>,
}

#[derive(Default)]
struct Provider {
    pool: Pool<Bounds, PackageName>,
    candidates: HashMap<NameId, Vec<SolvableId>>,
    requirements: HashMap<SolvableId, Vec<ConditionalRequirement>>,
}

impl Provider {
    fn requirements(&self, deps: &Requirements) -> Vec<ConditionalRequirement> {
        deps.iter()
            .map(|(name, bounds)| {
                let name = self.pool.intern_package_name(name.clone());
                self.pool.intern_version_set(name, bounds.clone()).into()
            })
            .collect()
    }
}

impl Interner for Provider {
    type NameId = NameId;
    type SolvableId = SolvableId;

    fn display_solvable(&self, id: SolvableId) -> impl fmt::Display + '_ {
        let solvable = self.pool.resolve_solvable(id);
        format!("{}@{}", self.display_name(solvable.name), solvable.record)
    }

    fn display_name(&self, id: NameId) -> impl fmt::Display + '_ {
        self.pool.resolve_package_name(id)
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

impl DependencyProvider for Provider {
    async fn filter_candidates(
        &self,
        candidates: &[SolvableId],
        set: VersionSetId,
        inverse: bool,
    ) -> Vec<SolvableId> {
        let Bounds(lo, hi) = self.pool.resolve_version_set(set);
        candidates
            .iter()
            .copied()
            .filter(|&id| {
                let version = &self.pool.resolve_solvable(id).record;
                (version >= lo && hi.as_ref().is_none_or(|hi| version <= hi)) != inverse
            })
            .collect()
    }

    async fn get_candidates(&self, name: NameId) -> Option<Candidates> {
        Some(Candidates {
            candidates: self.candidates.get(&name)?.clone(),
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

fn resolve(universe: &Universe) -> Result<(Selection, u128, u128), Box<dyn Error>> {
    let encoding_started = Instant::now();
    let mut provider = Provider::default();
    for (name, releases) in &universe.packages {
        let name_id = provider.pool.intern_package_name(name.clone());
        for (version, deps) in releases {
            let id = provider.pool.intern_solvable(name_id, version.clone());
            provider.candidates.entry(name_id).or_default().push(id);
            provider
                .requirements
                .insert(id, provider.requirements(deps));
        }
    }
    let problem = Problem::new().requirements(provider.requirements(&universe.roots));
    let mut solver = Solver::new(provider);
    let encoding_nanos = encoding_started.elapsed().as_nanos();
    let started = Instant::now();
    let selected = match solver.solve(problem) {
        Ok(selected) => selected,
        Err(UnsolvableOrCancelled::Unsolvable(conflict)) => {
            return Err(conflict.display_user_friendly(&solver).to_string().into());
        }
        Err(UnsolvableOrCancelled::Cancelled(_)) => return Err("Resolvo was cancelled".into()),
    };
    let solve_nanos = started.elapsed().as_nanos();
    let pool = &solver.provider().pool;
    Ok((
        selected
            .into_iter()
            .map(|id| {
                let record = pool.resolve_solvable(id);
                (
                    pool.resolve_package_name(record.name).clone(),
                    record.record.clone(),
                )
            })
            .collect(),
        encoding_nanos,
        solve_nanos,
    ))
}

pub(super) struct Resolution {
    pub lock: Lockfile,
    pub encoding_nanos: u128,
    pub solve_nanos: u128,
    pub releases: usize,
    pub requirements: usize,
}

pub(super) fn lock(
    root: &ResolveRoot,
    registry: &LocalRegistry,
) -> Result<Resolution, Box<dyn Error>> {
    let universe: Universe = serde_json::from_slice(&fs::read("universe.json")?)?;
    let (selected, encoding, solve) = resolve(&universe)?;
    let source = registry.source();
    let edges = |deps: &Requirements| -> Result<Vec<LockedDependency>, Box<dyn Error>> {
        deps.keys()
            .map(|name| {
                Ok(LockedDependency {
                    name: name.clone(),
                    version: selected
                        .get(name)
                        .ok_or("missing locked dependency")?
                        .clone(),
                    source: source.clone(),
                    cfg: None,
                })
            })
            .collect()
    };
    let mut packages = vec![LockedPackage {
        name: root.package.name.clone(),
        version: root.package.version.clone(),
        source: root.package.source.clone(),
        checksum: None,
        sha256: None,
        download_url: None,
        features: BTreeMap::new(),
        dependencies: edges(&universe.roots)?,
    }];
    for (name, version) in &selected {
        let summary = registry.package(&PackageId {
            name: name.clone(),
            version: version.clone(),
            source: source.clone(),
        })?;
        packages.push(LockedPackage {
            name: name.clone(),
            version: version.clone(),
            source: source.clone(),
            checksum: Some(summary.checksum),
            sha256: summary.sha256,
            download_url: summary.download_url,
            features: BTreeMap::new(),
            dependencies: edges(&universe.packages[name][version])?,
        });
    }
    let releases = universe.packages.values().map(BTreeMap::len).sum();
    let requirements = universe.roots.len()
        + universe
            .packages
            .values()
            .flat_map(BTreeMap::values)
            .map(BTreeMap::len)
            .sum::<usize>();
    Ok(Resolution {
        lock: Lockfile {
            version: FORMAT_VERSION,
            targets: root.targets.clone(),
            roots: vec![LockedRoot {
                source: root.package.source.clone(),
                targets: root.targets.clone(),
            }],
            packages,
        },
        encoding_nanos: encoding,
        solve_nanos: solve,
        releases,
        requirements,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_newest_feasible_release() {
        let universe: Universe = serde_json::from_str(
            r#"{
            "roots":{"app":["1.0.0",null]},
            "packages":{
                "app":{"1.0.0":{"dep":["1.0.0","1.0.0"]},"2.0.0":{"dep":["2.0.0",null]},
                       "3.0.0":{"dep":["3.0.0",null]}},
                "dep":{"1.0.0":{},"2.0.0":{}}
            }
        }"#,
        )
        .unwrap();
        let (selected, _, _) = resolve(&universe).unwrap();
        assert_eq!(selected[&"app".parse().unwrap()], Version::new(2, 0, 0));
        assert_eq!(selected[&"dep".parse().unwrap()], Version::new(2, 0, 0));
    }

    #[test]
    fn handles_empty_and_infeasible_universes() {
        let mut universe = Universe {
            roots: BTreeMap::new(),
            packages: BTreeMap::new(),
        };
        assert!(resolve(&universe).unwrap().0.is_empty());
        universe
            .roots
            .insert("app".parse().unwrap(), Bounds(Version::new(1, 0, 0), None));
        assert!(resolve(&universe).is_err());
    }
}
