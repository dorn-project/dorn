//! Resolves dependency requests to a lockfile. Does not build or install packages.

#[cfg(test)]
mod tests;

use std::{
    cell::RefCell,
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    fmt,
};

use boba_core::{
    DependencySpec, PackageId, PackageKey, PackageSummary, SourceId, Target, Version, cfg::CfgExpr,
};
use boba_lockfile::{FORMAT_VERSION, LockedDependency, LockedPackage, Lockfile};
use boba_registry::Registry;
use pubgrub::{
    DefaultStringReporter, Dependencies, DependencyConstraints, DependencyProvider,
    PackageResolutionStatistics, PubGrubError, Ranges, Reporter,
};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("dependency conflict: {0}")]
    Conflict(String),
    #[error("no registry adapter configured for {0}")]
    MissingRegistry(SourceId),
    #[error("duplicate metadata for {0:?}")]
    DuplicateVersion(PackageId),
    #[error("registry {source_id}: {source}")]
    Registry {
        source_id: SourceId,
        source: Box<boba_registry::Error>,
    },
    #[error("coverage for {0:?} cannot be represented by target cfg")]
    UnrepresentableTargets(Vec<Target>),
    #[error("invalid resolver request: {0}")]
    Request(&'static str),
    #[error(transparent)]
    Lock(#[from] boba_lockfile::Error),
    #[error("unimplemented: {0}")]
    Unimplemented(&'static str),
}

#[derive(Clone, Debug)]
pub struct ResolveRequest {
    pub root: PackageId,
    pub roots: Vec<DependencySpec>,
    pub targets: Vec<Target>,
    pub locked: Option<Lockfile>,
    pub policy: VersionPolicy,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VersionPolicy {
    Newest,
    PreferLocked,
    Minimal,
}

pub type Registries = BTreeMap<SourceId, Box<dyn Registry>>;

/// The same request and registry contents must produce byte-identical locks.
pub trait Solver {
    fn name(&self) -> &'static str;
    fn solve(&self, req: &ResolveRequest, registries: &Registries) -> Result<Lockfile, Error>;
}

/// Solve targets in canonical order, preferring versions already selected on earlier targets.
/// Optional dependencies and feature requests are not resolved yet.
pub struct PubGrubSolver;

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
enum Node {
    Root,
    Package(PackageKey),
}

impl fmt::Display for Node {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Root => f.write_str("project root"),
            Self::Package(key) => write!(f, "{} ({})", key.name, key.source),
        }
    }
}

type Versions = BTreeMap<Version, PackageSummary>;
type Selection = BTreeMap<PackageKey, Version>;

struct Catalog<'a> {
    registries: &'a Registries,
    entries: RefCell<BTreeMap<PackageKey, Versions>>,
}

impl Catalog<'_> {
    fn with_versions<T>(
        &self,
        key: &PackageKey,
        get: impl FnOnce(&Versions) -> T,
    ) -> Result<T, Error> {
        let mut entries = self.entries.borrow_mut();
        let versions = match entries.entry(key.clone()) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => {
                let registry = self
                    .registries
                    .get(&key.source)
                    .ok_or_else(|| Error::MissingRegistry(key.source.clone()))?;
                let mut versions = Versions::new();
                for summary in registry
                    .versions(&key.name)
                    .map_err(|source| Error::Registry {
                        source_id: key.source.clone(),
                        source: Box::new(source),
                    })?
                {
                    if summary.id.key() == *key {
                        let version = summary.id.version.clone();
                        if let Some(prior) = versions.insert(version, summary) {
                            return Err(Error::DuplicateVersion(prior.id));
                        }
                    }
                }
                entry.insert(versions)
            }
        };
        Ok(get(versions))
    }
}

struct Provider<'a> {
    req: &'a ResolveRequest,
    catalog: &'a Catalog<'a>,
    target: &'a Target,
    reused: &'a BTreeMap<PackageKey, BTreeSet<Version>>,
    locked: Selection,
}

fn active<'a>(
    deps: &'a [DependencySpec],
    target: &'a Target,
) -> impl Iterator<Item = &'a DependencySpec> {
    deps.iter()
        .filter(|dep| !dep.optional && dep.cfg.as_ref().is_none_or(|cfg| cfg.eval(target)))
}

fn dep_key(dep: &DependencySpec) -> PackageKey {
    PackageKey {
        source: dep.source.clone(),
        name: dep.name.clone(),
    }
}

impl DependencyProvider for Provider<'_> {
    type P = Node;
    type V = Version;
    type VS = Ranges<Version>;
    type Priority = (Reverse<usize>, Reverse<Node>);
    type M = String;
    type Err = Error;

    fn prioritize(
        &self,
        node: &Node,
        range: &Self::VS,
        _: &PackageResolutionStatistics,
    ) -> Self::Priority {
        let count = match node {
            Node::Root => 1,
            Node::Package(key) => self
                .catalog
                .entries
                .borrow()
                .get(key)
                .map_or(0, |versions| {
                    versions
                        .keys()
                        .filter(|version| range.contains(version))
                        .count()
                }),
        };
        (Reverse(count), Reverse(node.clone()))
    }

    fn choose_version(&self, node: &Node, range: &Self::VS) -> Result<Option<Version>, Error> {
        let Node::Package(key) = node else {
            return Ok(
                Some(self.req.root.version.clone()).filter(|version| range.contains(version))
            );
        };
        self.catalog.with_versions(key, |versions| {
            let allowed =
                |version: &Version| range.contains(version) && versions.contains_key(version);
            let locked = self.locked.get(key).filter(|version| allowed(version));
            if let Some(reused) = self.reused.get(key) {
                if let Some(locked) = locked.filter(|version| reused.contains(*version)) {
                    return Some(locked.clone());
                }
                let found = match self.req.policy {
                    VersionPolicy::Minimal => reused.iter().find(|version| allowed(version)),
                    _ => reused.iter().rev().find(|version| allowed(version)),
                };
                if let Some(version) = found {
                    return Some(version.clone());
                }
            }
            if let Some(locked) = locked {
                return Some(locked.clone());
            }
            match self.req.policy {
                VersionPolicy::Minimal => versions
                    .keys()
                    .find(|version| range.contains(version))
                    .cloned(),
                _ => versions
                    .keys()
                    .rev()
                    .find(|version| range.contains(version))
                    .cloned(),
            }
        })
    }

    fn get_dependencies(
        &self,
        node: &Node,
        version: &Version,
    ) -> Result<Dependencies<Node, Self::VS, String>, Error> {
        let summary;
        let deps = match node {
            Node::Root => &self.req.roots,
            Node::Package(key) => {
                let Some(found) = self
                    .catalog
                    .with_versions(key, |versions| versions.get(version).cloned())?
                else {
                    return Ok(Dependencies::Unavailable("not indexed".into()));
                };
                summary = found;
                &summary.dependencies
            }
        };
        let mut constraints = DependencyConstraints::<Node, Self::VS>::default();
        for dep in active(deps, self.target) {
            let key = dep_key(dep);
            let range = self.catalog.with_versions(&key, |versions| {
                versions
                    .keys()
                    .filter(|version| dep.req.matches(version))
                    .fold(Ranges::empty(), |range, version| {
                        range.union(&Ranges::singleton(version.clone()))
                    })
            })?;
            constraints
                .entry(Node::Package(key))
                .and_modify(|old| *old = old.intersection(&range))
                .or_insert(range);
        }
        Ok(Dependencies::Available(constraints))
    }
}

type Edges = BTreeMap<(PackageId, PackageId), BTreeMap<usize, BTreeSet<Option<CfgExpr>>>>;

impl Solver for PubGrubSolver {
    fn name(&self) -> &'static str {
        "pubgrub"
    }

    fn solve(&self, req: &ResolveRequest, registries: &Registries) -> Result<Lockfile, Error> {
        if !matches!(req.root.source, SourceId::Path(_)) {
            return Err(Error::Request("the root must have a path source"));
        }
        if req.targets.is_empty() {
            return Err(Error::Request("at least one target is required"));
        }
        let mut targets = req.targets.clone();
        targets.sort_by_cached_key(ToString::to_string);
        targets.dedup();
        let catalog = Catalog {
            registries,
            entries: RefCell::default(),
        };
        let mut reused = BTreeMap::<_, BTreeSet<_>>::new();
        let mut packages = BTreeMap::from([(req.root.clone(), None)]);
        let mut edges = Edges::new();

        for (index, target) in targets.iter().enumerate() {
            let mut locked = Selection::new();
            if req.policy == VersionPolicy::PreferLocked {
                if let Some(lock) = req
                    .locked
                    .as_ref()
                    .filter(|lock| lock.targets.contains(target))
                {
                    for package in lock.graph_for(target)?.packages {
                        locked.insert(
                            PackageKey {
                                source: package.source.clone(),
                                name: package.name.clone(),
                            },
                            package.version.clone(),
                        );
                    }
                }
            }
            let provider = Provider {
                req,
                catalog: &catalog,
                target,
                reused: &reused,
                locked,
            };
            let selected = pubgrub::resolve(&provider, Node::Root, req.root.version.clone())
                .map_err(|error| match error {
                    PubGrubError::NoSolution(tree) => Error::Conflict(format!(
                        "{target}: {}",
                        DefaultStringReporter::report(&tree)
                    )),
                    PubGrubError::ErrorRetrievingDependencies { source, .. }
                    | PubGrubError::ErrorChoosingVersion { source, .. }
                    | PubGrubError::ErrorInShouldCancel(source) => source,
                })?;
            let selected: Selection = selected
                .into_iter()
                .filter_map(|(node, version)| match node {
                    Node::Root => None,
                    Node::Package(key) => Some((key, version)),
                })
                .collect();
            record_edges(&mut edges, &req.root, &req.roots, &selected, index, target)?;
            for (key, version) in &selected {
                reused
                    .entry(key.clone())
                    .or_default()
                    .insert(version.clone());
                let summary = catalog
                    .with_versions(key, |versions| versions.get(version).cloned())?
                    .ok_or(Error::Request("solver selected an unindexed version"))?;
                record_edges(
                    &mut edges,
                    &summary.id,
                    &summary.dependencies,
                    &selected,
                    index,
                    target,
                )?;
                packages.insert(summary.id, Some(summary.checksum));
            }
        }

        let mut dependencies = BTreeMap::<PackageId, Vec<LockedDependency>>::new();
        for ((from, to), coverage) in edges {
            dependencies
                .entry(from)
                .or_default()
                .push(LockedDependency {
                    name: to.name,
                    version: to.version,
                    source: to.source,
                    cfg: edge_cfg(&targets, &coverage)?,
                });
        }
        Ok(Lockfile {
            version: FORMAT_VERSION,
            targets,
            packages: packages
                .into_iter()
                .map(|(id, checksum)| LockedPackage {
                    dependencies: dependencies.remove(&id).unwrap_or_default(),
                    name: id.name,
                    version: id.version,
                    source: id.source,
                    checksum,
                })
                .collect(),
        })
    }
}

fn record_edges(
    edges: &mut Edges,
    from: &PackageId,
    deps: &[DependencySpec],
    selected: &Selection,
    index: usize,
    target: &Target,
) -> Result<(), Error> {
    for dep in active(deps, target) {
        let version = selected
            .get(&dep_key(dep))
            .ok_or(Error::Request("solver omitted an active dependency"))?;
        let to = PackageId {
            source: dep.source.clone(),
            name: dep.name.clone(),
            version: version.clone(),
        };
        edges
            .entry((from.clone(), to))
            .or_default()
            .entry(index)
            .or_default()
            .insert(dep.cfg.clone());
    }
    Ok(())
}

fn edge_cfg(
    targets: &[Target],
    coverage: &BTreeMap<usize, BTreeSet<Option<CfgExpr>>>,
) -> Result<Option<CfgExpr>, Error> {
    if coverage.len() == targets.len() {
        return Ok(None);
    }
    let matches = |cfg: &CfgExpr| {
        targets
            .iter()
            .enumerate()
            .all(|(i, target)| cfg.eval(target) == coverage.contains_key(&i))
    };
    if let Some(declared) = coverage
        .values()
        .flatten()
        .flatten()
        .find(|cfg| matches(cfg))
    {
        return Ok(Some(declared.clone()));
    }
    let covered: Vec<_> = coverage.keys().map(|&i| targets[i].clone()).collect();
    let cfg = CfgExpr::for_targets(&covered);
    if !matches(&cfg) {
        return Err(Error::UnrepresentableTargets(covered));
    }
    Ok(Some(cfg))
}
