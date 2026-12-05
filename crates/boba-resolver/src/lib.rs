//! Resolves dependency requests to a lockfile. Does not build or install packages.

mod exact;
mod resolvo;
#[cfg(test)]
mod tests;

#[doc(hidden)]
pub use exact::research;
pub use exact::{
    BuildVariant, ExactSolver, ExactSubset, ModelFeatures, PreparedExact, SelectedVariant,
};
pub use resolvo::{ResolvoSolver, ResolvoStats};

use std::{
    cell::RefCell,
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    fmt,
};

use boba_core::{
    DependencySpec, PackageId, PackageKey, PackageSummary, SourceId, Target, Version, cfg::CfgExpr,
};
use boba_lockfile::{FORMAT_VERSION, LockedDependency, LockedPackage, LockedRoot, Lockfile};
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
    pub roots: Vec<ResolveRoot>,
    pub locked: Option<Lockfile>,
    pub policy: VersionPolicy,
}

#[derive(Clone, Debug)]
pub struct ResolveRoot {
    pub package: PackageId,
    pub dependencies: Vec<DependencySpec>,
    pub targets: Vec<Target>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum VersionPolicy {
    Newest,
    PreferLocked,
    Minimal,
    PreferVersions(BTreeMap<PackageKey, BTreeSet<Version>>),
}

pub type Registries = BTreeMap<SourceId, Box<dyn Registry>>;

/// The same request and registry contents must produce byte-identical locks.
pub trait Solver {
    fn name(&self) -> &'static str;
    fn solve(&self, req: &ResolveRequest, registries: &Registries) -> Result<Lockfile, Error>;
}

/// Solve targets in canonical order, preferring versions already selected on earlier targets.
pub struct PubGrubSolver;

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
enum Node {
    Root,
    Package(PackageKey),
    Feature(PackageKey, String),
}

impl fmt::Display for Node {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Root => f.write_str("project root"),
            Self::Package(key) => write!(f, "{} ({})", key.name, key.source),
            Self::Feature(key, feature) => {
                write!(f, "{} feature {feature:?} ({})", key.name, key.source)
            }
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
    roots: Vec<&'a ResolveRoot>,
}

fn active<'a>(
    deps: &'a [DependencySpec],
    target: &'a Target,
) -> impl Iterator<Item = &'a DependencySpec> {
    deps.iter()
        .filter(|dep| dep.cfg.as_ref().is_none_or(|cfg| cfg.eval(target)))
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
            Node::Package(key) | Node::Feature(key, _) => self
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
        let key = match node {
            Node::Package(key) | Node::Feature(key, _) => key,
            Node::Root => {
                return Ok(Some(Version::new(0, 0, 0)).filter(|version| range.contains(version)));
            }
        };
        self.catalog.with_versions(key, |versions| {
            let allowed =
                |version: &Version| range.contains(version) && versions.contains_key(version);
            if let VersionPolicy::PreferVersions(preferred) = &self.req.policy {
                if let Some(version) = preferred
                    .get(key)
                    .and_then(|versions| versions.iter().rev().find(|version| allowed(version)))
                {
                    return Some(version.clone());
                }
            }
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
        let mut constraints = DependencyConstraints::<Node, Self::VS>::default();
        let (key, feature) = match node {
            Node::Root => {
                for root in &self.roots {
                    for dep in active(&root.dependencies, self.target).filter(|dep| !dep.optional) {
                        self.add_dependency(&mut constraints, dep)?;
                    }
                }
                return Ok(Dependencies::Available(constraints));
            }
            Node::Package(key) => (key, None),
            Node::Feature(key, feature) => (key, Some(feature)),
        };
        let Some(summary) = self
            .catalog
            .with_versions(key, |versions| versions.get(version).cloned())?
        else {
            return Ok(Dependencies::Unavailable("not indexed".into()));
        };
        if let Some(feature) = feature {
            let implications = match summary.features.get(feature) {
                Some(implied) => implied.as_slice(),
                None if feature == "default" => &[],
                None => {
                    return Ok(Dependencies::Unavailable(format!(
                        "feature {feature:?} is not defined"
                    )));
                }
            };
            constraints.insert(
                Node::Package(key.clone()),
                Ranges::singleton(version.clone()),
            );
            for implied in implications {
                if let Some(name) = implied.strip_prefix("dep:") {
                    if !summary
                        .dependencies
                        .iter()
                        .any(|dep| dep.optional && dep.name.to_string() == name)
                    {
                        return Ok(Dependencies::Unavailable(format!(
                            "optional dependency {name:?} is not defined"
                        )));
                    }
                    for dep in active(&summary.dependencies, self.target)
                        .filter(|dep| dep.optional && dep.name.to_string() == name)
                    {
                        self.add_dependency(&mut constraints, dep)?;
                    }
                } else if implied != feature {
                    constrain(
                        &mut constraints,
                        Node::Feature(key.clone(), implied.clone()),
                        Ranges::singleton(version.clone()),
                    );
                }
            }
        } else {
            for dep in active(&summary.dependencies, self.target).filter(|dep| !dep.optional) {
                self.add_dependency(&mut constraints, dep)?;
            }
        }
        Ok(Dependencies::Available(constraints))
    }
}

fn constrain(
    constraints: &mut DependencyConstraints<Node, Ranges<Version>>,
    node: Node,
    range: Ranges<Version>,
) {
    constraints
        .entry(node)
        .and_modify(|old| *old = old.intersection(&range))
        .or_insert(range);
}

impl Provider<'_> {
    fn add_dependency(
        &self,
        constraints: &mut DependencyConstraints<Node, Ranges<Version>>,
        dep: &DependencySpec,
    ) -> Result<(), Error> {
        let key = dep_key(dep);
        let range = self.catalog.with_versions(&key, |versions| {
            versions
                .keys()
                .filter(|version| dep.req.matches(version))
                .fold(Ranges::empty(), |range, version| {
                    range.union(&Ranges::singleton(version.clone()))
                })
        })?;
        constrain(constraints, Node::Package(key.clone()), range.clone());
        for feature in dep
            .features
            .iter()
            .map(String::as_str)
            .chain(dep.default_features.then_some("default"))
        {
            constrain(
                constraints,
                Node::Feature(key.clone(), feature.into()),
                range.clone(),
            );
        }
        Ok(())
    }
}

type Edges = BTreeMap<(PackageId, PackageId), BTreeMap<usize, BTreeSet<Option<CfgExpr>>>>;

impl Solver for PubGrubSolver {
    fn name(&self) -> &'static str {
        "pubgrub"
    }

    fn solve(&self, req: &ResolveRequest, registries: &Registries) -> Result<Lockfile, Error> {
        solve(req, registries, |_| Ok(None))
    }
}

fn solve(
    req: &ResolveRequest,
    registries: &Registries,
    optimize: impl FnMut(&Provider<'_>) -> Result<Option<Selection>, Error>,
) -> Result<Lockfile, Error> {
    solve_catalog(
        req,
        &Catalog {
            registries,
            entries: RefCell::default(),
        },
        optimize,
    )
}

fn solve_catalog(
    req: &ResolveRequest,
    catalog: &Catalog<'_>,
    mut optimize: impl FnMut(&Provider<'_>) -> Result<Option<Selection>, Error>,
) -> Result<Lockfile, Error> {
    if req
        .roots
        .iter()
        .any(|root| !matches!(root.package.source, SourceId::Path(_)) || root.targets.is_empty())
    {
        return Err(Error::Request(
            "roots must have a path source and at least one target",
        ));
    }
    if req.roots.is_empty() {
        return Err(Error::Request("at least one target is required"));
    }
    let mut targets: Vec<_> = req
        .roots
        .iter()
        .flat_map(|root| root.targets.iter().cloned())
        .collect();
    targets.sort_by_cached_key(ToString::to_string);
    targets.dedup();
    let mut reused = BTreeMap::<_, BTreeSet<_>>::new();
    let mut packages: BTreeMap<_, _> = req
        .roots
        .iter()
        .map(|root| (root.package.clone(), (None, None, None)))
        .collect();
    let mut edges = Edges::new();
    let mut feature_targets = BTreeMap::<PackageId, BTreeMap<String, Vec<Target>>>::new();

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
            catalog,
            target,
            reused: &reused,
            locked,
            roots: req
                .roots
                .iter()
                .filter(|root| root.targets.contains(target))
                .collect(),
        };
        let mut enabled = BTreeMap::<_, BTreeSet<_>>::new();
        let selected: Selection = if let Some(selected) = optimize(&provider)? {
            selected
        } else {
            let resolved = pubgrub::resolve(&provider, Node::Root, Version::new(0, 0, 0)).map_err(
                |error| match error {
                    PubGrubError::NoSolution(tree) => Error::Conflict(format!(
                        "{target}: {}",
                        DefaultStringReporter::report(&tree)
                    )),
                    PubGrubError::ErrorRetrievingDependencies { source, .. }
                    | PubGrubError::ErrorChoosingVersion { source, .. }
                    | PubGrubError::ErrorInShouldCancel(source) => source,
                },
            )?;
            resolved
                .into_iter()
                .filter_map(|(node, version)| match node {
                    Node::Root => None,
                    Node::Package(key) => Some((key, version)),
                    Node::Feature(key, name) => {
                        enabled.entry(key).or_default().insert(name);
                        None
                    }
                })
                .collect()
        };
        for root in &provider.roots {
            record_edges(
                &mut edges,
                &root.package,
                active(&root.dependencies, target).filter(|dep| !dep.optional),
                &selected,
                index,
            )?;
        }
        for (key, version) in &selected {
            reused
                .entry(key.clone())
                .or_default()
                .insert(version.clone());
            let summary = catalog
                .with_versions(key, |versions| versions.get(version).cloned())?
                .ok_or(Error::Request("solver selected an unindexed version"))?;
            let mut optional = BTreeSet::new();
            for feature in enabled.get(key).into_iter().flatten() {
                if let Some(implied) = summary.features.get(feature) {
                    optional.extend(implied.iter().filter_map(|name| name.strip_prefix("dep:")));
                    feature_targets
                        .entry(summary.id.clone())
                        .or_default()
                        .entry(feature.clone())
                        .or_default()
                        .push(target.clone());
                }
            }
            record_edges(
                &mut edges,
                &summary.id,
                active(&summary.dependencies, target).filter(|dep| {
                    !dep.optional || optional.contains(dep.name.to_string().as_str())
                }),
                &selected,
                index,
            )?;
            packages.insert(
                summary.id,
                (Some(summary.checksum), summary.sha256, summary.download_url),
            );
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
        roots: req
            .roots
            .iter()
            .map(|root| LockedRoot {
                source: root.package.source.clone(),
                targets: root.targets.clone(),
            })
            .collect(),
        packages: packages
            .into_iter()
            .map(|(id, (checksum, sha256, download_url))| LockedPackage {
                dependencies: dependencies.remove(&id).unwrap_or_default(),
                features: feature_targets.remove(&id).unwrap_or_default(),
                name: id.name,
                version: id.version,
                source: id.source,
                checksum,
                sha256,
                download_url,
            })
            .collect(),
    })
}

fn record_edges<'a>(
    edges: &mut Edges,
    from: &PackageId,
    deps: impl Iterator<Item = &'a DependencySpec>,
    selected: &Selection,
    index: usize,
) -> Result<(), Error> {
    for dep in deps {
        let version = selected
            .get(&dep_key(dep))
            .filter(|version| dep.req.matches(version))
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
