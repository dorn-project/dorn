//! Reads and writes reproducible dependency snapshots. Does not choose or fetch packages.

use std::{
    collections::{BTreeMap, BTreeSet},
    str::FromStr,
};

use dorn_core::{Digest, PackageName, SourceId, Target, Version, cfg::CfgExpr};
use serde::{Deserialize, Serialize};

pub const FORMAT_VERSION: u32 = 1;
/// The Git registry metadata format recorded by `[[registry]]` snapshots.
pub const REGISTRY_FORMAT: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid or duplicate lock root {0}")]
    InvalidRoot(SourceId),
    #[error("locked feature {0:?} uses an uncovered target")]
    FeatureTarget(String),
    #[error("invalid lockfile: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("could not encode lockfile: {0}")]
    Serialize(#[from] toml::ser::Error),
    #[error("unsupported lockfile version {0}")]
    UnsupportedVersion(u32),
    #[error("lockfile must cover at least one target")]
    NoTargets,
    #[error("lockfile does not cover {0}; relock for that target")]
    UncoveredTarget(Target),
    #[error("duplicate locked package: {0}")]
    DuplicatePackage(String),
    #[error("checksum must be absent for path packages and present otherwise: {0}")]
    InvalidChecksum(String),
    #[error("invalid pinned SHA-256 for {0}")]
    InvalidSha256(String),
    #[error("invalid pinned SHA-512 for {0}")]
    InvalidSha512(String),
    #[error("invalid or duplicate registry snapshot {0}")]
    InvalidRegistry(SourceId),
    #[error("locked package {package} depends on missing package {dependency}")]
    DanglingDependency { package: String, dependency: String },
    #[error("unimplemented: {0}")]
    Unimplemented(&'static str),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lockfile {
    pub version: u32,
    pub targets: Vec<Target>,
    #[serde(default)]
    pub roots: Vec<LockedRoot>,
    /// Pinned Git registry snapshots, shared by every package with the same source.
    #[serde(rename = "registry", default, skip_serializing_if = "Vec::is_empty")]
    pub registries: Vec<LockedRegistry>,
    #[serde(rename = "package", default, skip_serializing_if = "Vec::is_empty")]
    pub packages: Vec<LockedPackage>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockedRoot {
    pub source: SourceId,
    pub targets: Vec<Target>,
}

/// A signed Git registry v2 head; transport URL, ref and keys stay local policy.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockedRegistry {
    pub source: SourceId,
    pub format: u32,
    /// Full lowercase SHA-256 Git commit OID.
    pub revision: String,
    pub sequence: u64,
    pub manifest: Digest,
}

/// Selected release provenance retained for offline SBOMs.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct LockedProvenance {
    pub ecosystem: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream_revision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub importer_version: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockedPackage {
    pub name: PackageName,
    pub version: Version,
    pub source: SourceId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checksum: Option<Digest>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha512: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<LockedProvenance>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub features: BTreeMap<String, Vec<Target>>,
    #[serde(rename = "dependency", default, skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<LockedDependency>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LockedDependency {
    pub name: PackageName,
    pub version: Version,
    pub source: SourceId,
    pub cfg: Option<CfgExpr>,
}

#[derive(Debug, Eq, PartialEq)]
pub struct TargetGraph<'a> {
    pub packages: Vec<&'a LockedPackage>,
    /// Pairs of package indexes in this graph, from dependent to dependency.
    pub edges: Vec<(usize, usize)>,
}

type Identity<'a> = (&'a PackageName, &'a Version, &'a SourceId);
type Adjacency<'a> = Vec<Vec<(usize, Option<&'a CfgExpr>)>>;

impl LockedPackage {
    fn identity(&self) -> Identity<'_> {
        (&self.name, &self.version, &self.source)
    }
}

impl LockedDependency {
    fn identity(&self) -> Identity<'_> {
        (&self.name, &self.version, &self.source)
    }
}

fn lowercase_hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn describe((name, version, source): Identity<'_>) -> String {
    format!("{name} {version} ({source})")
}

impl FromStr for Lockfile {
    type Err = Error;

    fn from_str(input: &str) -> Result<Self, Error> {
        #[derive(Deserialize)]
        struct Header {
            version: u32,
        }

        let header: Header = toml::from_str(input)?;
        if header.version != FORMAT_VERSION {
            return Err(Error::UnsupportedVersion(header.version));
        }
        let mut lock: Self = toml::from_str(input)?;
        lock.adjacency()?;
        lock.canonicalize();
        Ok(lock)
    }
}

impl Lockfile {
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(input: &str) -> Result<Self, Error> {
        input.parse()
    }

    pub fn to_string(&self) -> Result<String, Error> {
        self.adjacency()?;
        let mut canonical = self.clone();
        canonical.canonicalize();
        Ok(format!(
            "# Generated by dorn. Do not edit.\n{}",
            toml::to_string(&canonical)?
        ))
    }

    /// Project the lock onto a covered target from its declared roots.
    pub fn graph_for(&self, target: &Target) -> Result<TargetGraph<'_>, Error> {
        let adjacency = self.adjacency()?;
        if !self.targets.contains(target) {
            return Err(Error::UncoveredTarget(target.clone()));
        }
        let mut pending: Vec<_> = self
            .packages
            .iter()
            .enumerate()
            .filter(|(_, package)| {
                self.roots
                    .iter()
                    .any(|root| root.source == package.source && root.targets.contains(target))
            })
            .map(|(index, _)| index)
            .collect();
        let mut visited = vec![false; self.packages.len()];
        let mut packages = Vec::new();
        let mut edges = Vec::new();
        while let Some(index) = pending.pop() {
            if std::mem::replace(&mut visited[index], true) {
                continue;
            }
            packages.push(index);
            for &(dependency, condition) in &adjacency[index] {
                if condition.is_none_or(|cfg| cfg.eval(target)) {
                    edges.push((index, dependency));
                    pending.push(dependency);
                }
            }
        }
        packages.sort_by_cached_key(|&index| {
            let (name, version, source) = self.packages[index].identity();
            (name, version, source.to_string())
        });
        let mut graph_index = vec![0; self.packages.len()];
        for (index, &original) in packages.iter().enumerate() {
            graph_index[original] = index;
        }
        let mut edges: Vec<_> = edges
            .into_iter()
            .map(|(from, to)| (graph_index[from], graph_index[to]))
            .collect();
        edges.sort_unstable();
        edges.dedup();
        Ok(TargetGraph {
            packages: packages
                .into_iter()
                .map(|index| &self.packages[index])
                .collect(),
            edges,
        })
    }

    fn canonicalize(&mut self) {
        self.targets.sort_by_cached_key(ToString::to_string);
        self.targets.dedup();
        self.roots.sort_by(|a, b| a.source.cmp(&b.source));
        self.registries.sort_by(|a, b| a.source.cmp(&b.source));
        for root in &mut self.roots {
            root.targets.sort_by_cached_key(ToString::to_string);
            root.targets.dedup();
        }
        self.packages.sort_by_cached_key(|package| {
            (
                package.name.clone(),
                package.version.clone(),
                package.source.to_string(),
            )
        });
        for package in &mut self.packages {
            for targets in package.features.values_mut() {
                targets.sort_by_cached_key(ToString::to_string);
                targets.dedup();
            }
            package.dependencies.sort_by_cached_key(|edge| {
                (
                    edge.name.clone(),
                    edge.version.clone(),
                    edge.source.to_string(),
                    edge.cfg.as_ref().map(ToString::to_string),
                )
            });
        }
    }

    fn adjacency(&self) -> Result<Adjacency<'_>, Error> {
        if self.version != FORMAT_VERSION {
            return Err(Error::UnsupportedVersion(self.version));
        }
        if self.targets.is_empty() {
            return Err(Error::NoTargets);
        }
        let mut index = BTreeMap::new();
        for (position, package) in self.packages.iter().enumerate() {
            for (feature, targets) in &package.features {
                if targets.is_empty() || targets.iter().any(|target| !self.targets.contains(target))
                {
                    return Err(Error::FeatureTarget(feature.clone()));
                }
            }
            if package.checksum.is_none() != matches!(package.source, SourceId::Path(_)) {
                return Err(Error::InvalidChecksum(describe(package.identity())));
            }
            if package.sha256.as_ref().is_some_and(|hex| {
                package.checksum.is_none()
                    || hex.len() != 64
                    || !hex.bytes().all(|byte| byte.is_ascii_hexdigit())
            }) {
                return Err(Error::InvalidSha256(describe(package.identity())));
            }
            if package
                .sha512
                .as_ref()
                .is_some_and(|hex| package.checksum.is_none() || !lowercase_hex(hex, 128))
            {
                return Err(Error::InvalidSha512(describe(package.identity())));
            }
            if index.insert(package.identity(), position).is_some() {
                return Err(Error::DuplicatePackage(describe(package.identity())));
            }
        }
        let mut registries = BTreeSet::new();
        for registry in &self.registries {
            if !matches!(registry.source, SourceId::Registry { .. })
                || registry.format != REGISTRY_FORMAT
                || !lowercase_hex(&registry.revision, 64)
                || registry.revision.bytes().all(|byte| byte == b'0')
                || !registries.insert(&registry.source)
            {
                return Err(Error::InvalidRegistry(registry.source.clone()));
            }
        }
        let mut roots = BTreeSet::new();
        for root in &self.roots {
            if !matches!(root.source, SourceId::Path(_))
                || !roots.insert(&root.source)
                || root.targets.is_empty()
                || root
                    .targets
                    .iter()
                    .any(|target| !self.targets.contains(target))
                || self
                    .packages
                    .iter()
                    .filter(|package| package.source == root.source)
                    .count()
                    != 1
            {
                return Err(Error::InvalidRoot(root.source.clone()));
            }
        }
        self.packages
            .iter()
            .map(|package| {
                package
                    .dependencies
                    .iter()
                    .map(|edge| {
                        let position = index.get(&edge.identity()).ok_or_else(|| {
                            Error::DanglingDependency {
                                package: describe(package.identity()),
                                dependency: describe(edge.identity()),
                            }
                        })?;
                        Ok((*position, edge.cfg.as_ref()))
                    })
                    .collect()
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(name: &str, version: &str, source: SourceId) -> LockedPackage {
        let checksum = (!matches!(source, SourceId::Path(_))).then(|| Digest::of(b"source"));
        LockedPackage {
            name: name.parse().unwrap(),
            version: version.parse().unwrap(),
            source,
            checksum,
            sha256: None,
            sha512: None,
            download_url: None,
            provenance: None,
            features: BTreeMap::new(),
            dependencies: Vec::new(),
        }
    }

    fn edge(package: &LockedPackage, condition: Option<&str>) -> LockedDependency {
        LockedDependency {
            name: package.name.clone(),
            version: package.version.clone(),
            source: package.source.clone(),
            cfg: condition.map(|cfg| cfg.parse().unwrap()),
        }
    }

    fn universal_lock() -> Lockfile {
        let mut root = package("demo", "1.0.0", SourceId::path("project").unwrap());
        let posix = package("madler/zlib", "1.3.0", SourceId::default_registry());
        let other_source = package(
            "madler/zlib",
            "1.3.0",
            "registry+conan+https://conan.example/".parse().unwrap(),
        );
        let mut windows = package("madler/zlib", "1.3.1", SourceId::default_registry());
        let extra = package(
            "win-helper",
            "1.0.0",
            "git+https://example.org/helper#rev".parse().unwrap(),
        );
        root.dependencies = vec![
            edge(&windows, Some("cfg(windows)")),
            edge(&posix, Some("cfg(unix)")),
        ];
        windows.dependencies.push(edge(&extra, None));
        let targets: Vec<Target> = ["x86_64-linux-gnu", "x86_64-windows-msvc", "aarch64-macos"]
            .map(|value| value.parse().unwrap())
            .into();
        Lockfile {
            version: FORMAT_VERSION,
            roots: vec![LockedRoot {
                source: root.source.clone(),
                targets: targets.clone(),
            }],
            targets,
            registries: Vec::new(),
            packages: vec![windows, extra, root, other_source, posix],
        }
    }

    #[test]
    fn projects_only_active_reachable_packages_on_covered_targets() {
        let lock = universal_lock();
        for target in &lock.targets {
            let graph = lock.graph_for(target).unwrap();
            assert_eq!(graph.packages[0].name.to_string(), "demo");
            assert_eq!(graph.packages[1].name.to_string(), "madler/zlib");
            assert_eq!(graph.packages[1].source, SourceId::default_registry());
            if target.to_string() == "x86_64-windows-msvc" {
                assert_eq!(graph.packages[1].version, Version::new(1, 3, 1));
                assert_eq!(graph.packages[2].name.to_string(), "win-helper");
                assert_eq!(graph.edges, [(0, 1), (1, 2)]);
            } else {
                assert_eq!(graph.packages[1].version, Version::new(1, 3, 0));
                assert_eq!(graph.packages.len(), 2);
                assert_eq!(graph.edges, [(0, 1)]);
            }
        }
        let uncovered = "aarch64-windows-msvc".parse().unwrap();
        assert!(
            matches!(lock.graph_for(&uncovered), Err(Error::UncoveredTarget(target)) if target == uncovered)
        );
    }

    #[test]
    fn round_trip_is_deterministic() {
        let mut lock = universal_lock();
        let text = lock.to_string().unwrap();
        assert!(text.starts_with("# Generated by dorn. Do not edit.\n"));
        assert!(text.contains("source = \"path+project\""));
        assert!(text.contains("[[package.dependency]]"));
        assert!(Lockfile::from_str(&text.replace("path+project", "path+C:/project")).is_err());
        let parsed = Lockfile::from_str(&text).unwrap();
        assert_eq!(parsed.packages[0].name.to_string(), "demo");
        assert_eq!(
            parsed.packages[0].dependencies[0].version,
            Version::new(1, 3, 0)
        );
        assert_eq!(
            parsed.packages[0].dependencies[1].version,
            Version::new(1, 3, 1)
        );
        assert_eq!(
            parsed
                .targets
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>(),
            ["aarch64-macos", "x86_64-linux-gnu", "x86_64-windows-msvc"]
        );
        assert_eq!(parsed.packages[2].source, SourceId::default_registry());
        assert_eq!(
            parsed.packages[1].source.to_string(),
            "registry+conan+https://conan.example/"
        );
        assert_eq!(parsed.to_string().unwrap(), text);
        lock.packages.reverse();
        for package in &mut lock.packages {
            package.dependencies.reverse();
        }
        lock.targets.reverse();
        lock.targets.push(lock.targets[0].clone());
        assert_eq!(lock.to_string().unwrap(), text);
    }

    #[test]
    fn path_sources_not_declared_as_roots_do_not_seed_the_graph() {
        let mut lock = universal_lock();
        let unused = SourceId::path("not-a-root").unwrap();
        lock.packages
            .push(package("unused", "1.0.0", unused.clone()));
        let target = lock.targets[0].clone();
        assert!(
            lock.graph_for(&target)
                .unwrap()
                .packages
                .iter()
                .all(|pkg| pkg.source != unused)
        );
        lock.roots.push(lock.roots[0].clone());
        assert!(matches!(lock.to_string(), Err(Error::InvalidRoot(_))));
    }

    #[test]
    fn handles_empty_locks_and_rejects_unknown_version() {
        let empty = Lockfile {
            version: FORMAT_VERSION,
            targets: vec!["aarch64-macos".parse().unwrap()],
            roots: Vec::new(),
            registries: Vec::new(),
            packages: Vec::new(),
        };
        assert_eq!(
            Lockfile::from_str(&empty.to_string().unwrap()).unwrap(),
            empty
        );
        let graph = empty.graph_for(&empty.targets[0]).unwrap();
        assert!(graph.packages.is_empty() && graph.edges.is_empty());
        assert!(matches!(
            Lockfile::from_str("version = 2"),
            Err(Error::UnsupportedVersion(2))
        ));
        assert!(Lockfile::from_str("").is_err());
    }

    #[test]
    fn rejects_inconsistent_locks_before_reading_or_writing() {
        let mut lock = universal_lock();
        type Case = (fn(&mut Lockfile), &'static str);
        let cases: [Case; 5] = [
            (
                |lock: &mut Lockfile| lock.targets.clear(),
                "lockfile must cover at least one target",
            ),
            (
                |lock: &mut Lockfile| lock.packages.push(lock.packages[0].clone()),
                "duplicate locked package",
            ),
            (
                |lock: &mut Lockfile| {
                    lock.packages.pop();
                },
                "depends on missing package",
            ),
            (
                |lock| {
                    lock.packages
                        .iter_mut()
                        .find(|package| matches!(package.source, SourceId::Path(_)))
                        .unwrap()
                        .checksum = Some(Digest::of(b"root"))
                },
                "checksum must be absent for path packages and present otherwise",
            ),
            (
                |lock| {
                    lock.packages
                        .iter_mut()
                        .find(|package| matches!(package.source, SourceId::Registry { .. }))
                        .unwrap()
                        .checksum = None
                },
                "checksum must be absent for path packages and present otherwise",
            ),
        ];
        for (mutate, error) in cases {
            mutate(&mut lock);
            assert!(lock.to_string().unwrap_err().to_string().contains(error));
            let unvalidated = toml::to_string(&lock).unwrap();
            assert!(
                Lockfile::from_str(&unvalidated)
                    .unwrap_err()
                    .to_string()
                    .contains(error)
            );
            lock = universal_lock();
        }
    }

    #[test]
    fn validates_registry_snapshots() {
        let mut lock = universal_lock();
        lock.registries.push(LockedRegistry {
            source: SourceId::default_registry(),
            format: REGISTRY_FORMAT,
            revision: "a".repeat(64),
            sequence: 7,
            manifest: Digest::of(b"manifest"),
        });
        lock.packages[1].sha512 = Some("b".repeat(128));
        let text = lock.to_string().unwrap();
        assert_eq!(
            Lockfile::from_str(&text).unwrap().to_string().unwrap(),
            text
        );

        let mut bad = lock.clone();
        bad.registries[0].revision = "A".repeat(64);
        assert!(bad.to_string().is_err());
        let mut bad = lock.clone();
        bad.registries.push(bad.registries[0].clone());
        assert!(bad.to_string().is_err());
        let mut bad = lock;
        bad.packages[1].sha512 = Some("b".repeat(127));
        assert!(bad.to_string().is_err());
    }
}
