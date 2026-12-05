use dorn_abi::{CRuntime, CompilerFamily, CompilerId, CxxStdlib};
use dorn_cache::ArtifactManifest;
use dorn_core::{Digest, SourceId, Version};
use dorn_lockfile::{FORMAT_VERSION, LockedDependency, LockedPackage, LockedRoot};

use super::*;

#[derive(Default)]
struct Cache {
    entries: BTreeSet<BuildKey>,
    fail: bool,
}

impl BinaryCache for Cache {
    fn lookup(&self, key: &BuildKey) -> Result<Option<ArtifactManifest>, dorn_cache::Error> {
        if self.fail {
            return Err(dorn_cache::Error::Schema(0));
        }
        Ok(self
            .entries
            .contains(key)
            .then_some(ArtifactManifest::default()))
    }

    fn store(&self, _: &BuildKey, _: &ArtifactManifest) -> Result<(), dorn_cache::Error> {
        unreachable!()
    }
}

impl CostModel for Cache {
    fn compile_cost(&self, _: &PlannedUnit) -> u64 {
        1
    }
}

fn fixture() -> (Lockfile, AbiProfile) {
    let target: Target = "x86_64-linux-gnu".parse().unwrap();
    let registry = SourceId::default_registry();
    let version = Version::new(1, 0, 0);
    let dependency = |name: &str| LockedDependency {
        name: name.parse().unwrap(),
        version: version.clone(),
        source: registry.clone(),
        cfg: None,
    };
    let package = |name: &str, dependencies| LockedPackage {
        name: name.parse().unwrap(),
        version: version.clone(),
        source: registry.clone(),
        checksum: Some(Digest::of(name.as_bytes())),
        sha256: None,
        sha512: None,
        download_url: None,
        provenance: None,
        features: BTreeMap::new(),
        dependencies,
    };
    let root = LockedPackage {
        source: SourceId::path(".").unwrap(),
        checksum: None,
        sha256: None,
        download_url: None,
        ..package("consumer", vec![dependency("alpha")])
    };
    let lock = Lockfile {
        version: FORMAT_VERSION,
        targets: vec![target.clone()],
        roots: vec![LockedRoot {
            source: root.source.clone(),
            targets: vec![target.clone()],
        }],
        registries: Vec::new(),
        packages: vec![
            package("alpha", vec![dependency("zeta")]),
            root,
            package("zeta", vec![]),
        ],
    };
    let abi = AbiProfile {
        target,
        compiler: CompilerId {
            family: CompilerFamily::Gcc,
            version,
        },
        cxx_stdlib: CxxStdlib::Libstdcxx,
        c_runtime: CRuntime::Glibc {
            min: Version::new(2, 35, 0),
        },
        cxx_standard: None,
        build_profile: "release".into(),
        flags: BTreeMap::new(),
    };
    (lock, abi)
}

fn request<'a>(lock: &'a Lockfile, abi: &AbiProfile) -> PlanRequest<'a> {
    PlanRequest {
        lock,
        abi: abi.clone(),
        target: abi.target.clone(),
        configs: BTreeMap::new(),
    }
}

#[test]
fn joint_planner_prefers_hits_and_breaks_ties_independently_of_input_order() {
    let (lock, abi) = fixture();
    let mut alternative = lock.clone();
    alternative.packages[2].checksum = Some(Digest::of(b"new archive"));
    let (first, second) = (request(&lock, &abi), request(&alternative, &abi));
    let mut cache = Cache::default();
    let plan = GreedyPlanner.plan(&second, &cache, &cache).unwrap();
    cache.entries.insert(plan.units[0].key);
    assert_eq!(
        JointPlanner
            .choose([first, second], &cache, &cache)
            .unwrap(),
        Some(&alternative)
    );
    cache.entries.clear();
    let choose = |a, b| {
        JointPlanner
            .choose([request(a, &abi), request(b, &abi)], &cache, &cache)
            .unwrap()
    };
    assert_eq!(choose(&lock, &alternative), choose(&alternative, &lock));
    assert_eq!(JointPlanner.choose([], &cache, &cache).unwrap(), None);
    let broken = Cache {
        fail: true,
        ..Cache::default()
    };
    assert!(matches!(
        JointPlanner.choose([request(&lock, &abi)], &broken, &cache),
        Err(Error::Cache(dorn_cache::Error::Schema(0)))
    ));
}

#[test]
fn plans_dependency_first_and_reuses_cached_keys() {
    let (mut lock, abi) = fixture();
    let mut req = request(&lock, &abi);
    let package = &lock.packages[2];
    let key = PackageKey {
        name: package.name.clone(),
        source: package.source.clone(),
    };
    let custom = BuildConfig {
        profile: "debug".into(),
        options: BTreeMap::from([("profile".into(), "option".into())]),
    };
    req.configs.insert(
        key.clone(),
        vec![
            custom.clone(),
            BuildConfig {
                profile: "ignored".into(),
                options: BTreeMap::new(),
            },
        ],
    );
    let mut cache = Cache::default();
    let first = GreedyPlanner.plan(&req, &cache, &cache).unwrap();
    let [zeta, alpha] = first.units.as_slice() else {
        panic!("expected two build units");
    };
    assert_eq!(zeta.package.name.leaf(), "zeta");
    assert!(zeta.deps.is_empty());
    assert_eq!(zeta.config, custom);
    assert_eq!(alpha.package.name.leaf(), "alpha");
    assert_eq!(alpha.deps, [0]);
    assert_eq!(alpha.config.profile, "release");
    assert_eq!(zeta.action, Action::BuildFromSource { key: zeta.key });
    cache.entries.insert(zeta.key);
    let second = GreedyPlanner.plan(&req, &cache, &cache).unwrap();
    assert_eq!(
        second.units[0].action,
        Action::FetchBinary { key: zeta.key }
    );
    assert_eq!(second.units[1], *alpha);
    req.configs.get_mut(&key).unwrap()[0].profile = "release".into();
    let changed = GreedyPlanner.plan(&req, &cache, &cache).unwrap();
    assert_ne!(changed.units[0].key, zeta.key);
    assert_ne!(changed.units[1].key, alpha.key);
    let configs = req.configs;
    lock.packages.reverse();
    let reordered = PlanRequest {
        configs,
        ..request(&lock, &abi)
    };
    assert_eq!(
        GreedyPlanner.plan(&reordered, &cache, &cache).unwrap(),
        changed
    );
}

#[test]
fn empty_and_invalid_graphs_are_distinct_from_cache_errors() {
    let (mut lock, abi) = fixture();
    let cache = Cache {
        fail: true,
        ..Cache::default()
    };
    assert!(matches!(
        GreedyPlanner.plan(&request(&lock, &abi), &cache, &cache),
        Err(Error::Cache(_))
    ));
    let first = &lock.packages[0];
    let edge = LockedDependency {
        name: first.name.clone(),
        version: first.version.clone(),
        source: first.source.clone(),
        cfg: None,
    };
    lock.packages[2].dependencies.push(edge);
    assert!(matches!(
        GreedyPlanner.plan(&request(&lock, &abi), &cache, &cache),
        Err(Error::Cycle)
    ));
    lock.packages.clear();
    lock.roots.clear();
    assert!(
        GreedyPlanner
            .plan(&request(&lock, &abi), &cache, &cache)
            .unwrap()
            .units
            .is_empty()
    );
    lock.targets.clear();
    assert!(matches!(
        GreedyPlanner.plan(&request(&lock, &abi), &cache, &cache),
        Err(Error::Lock(_))
    ));
}

#[test]
fn resolved_features_change_build_keys_and_backend_config() {
    let (mut lock, abi) = fixture();
    let cache = Cache::default();
    let before = GreedyPlanner
        .plan(&request(&lock, &abi), &cache, &cache)
        .unwrap();
    lock.packages[2]
        .features
        .insert("fast-mode".into(), lock.targets.clone());
    let after = GreedyPlanner
        .plan(&request(&lock, &abi), &cache, &cache)
        .unwrap();
    assert_eq!(after.units[0].config.options["feature.fast-mode"], "ON");
    assert_ne!(before.units[0].key, after.units[0].key);
    assert_ne!(before.units[1].key, after.units[1].key);
}

#[test]
fn planner_uses_highest_compatible_darwin_minimum_but_prefers_exact() {
    use dorn_cache::LocalBinaryCache;
    let (mut lock, mut abi) = fixture();
    let target = "aarch64-macos".parse::<Target>().unwrap();
    lock.targets = vec![target.clone()];
    lock.roots[0].targets = vec![target.clone()];
    abi.target = target;
    abi.compiler.family = CompilerFamily::AppleClang;
    abi.cxx_stdlib = CxxStdlib::Libcxx;
    abi.c_runtime = CRuntime::Darwin {
        min_os: Version::new(14, 0, 0),
    };
    let dir = tempfile::tempdir().unwrap();
    let cas = dorn_cas::LocalCas::open(dir.path().join("cas")).unwrap();
    let cache = LocalBinaryCache {
        root: dir.path().join("cache"),
        cas: &cas,
    };
    let req = request(&lock, &abi);
    let costs = Cache::default();
    assert!(cache.cached_versions().unwrap().is_empty());
    let plan = GreedyPlanner.plan(&req, &cache, &costs).unwrap();
    let original = &plan.units[0];
    let mut keys = Vec::new();
    for min in [12, 15, 13] {
        let mut provided = abi.clone();
        provided.c_runtime = CRuntime::Darwin {
            min_os: Version::new(min, 0, 0),
        };
        let input = BuildKeyInput {
            abi_fingerprint: provided.fingerprint(),
            ..original.key_input.clone()
        };
        let key = BuildKey::compute(&input);
        cache.store(&key, &ArtifactManifest::default()).unwrap();
        cache.record_abi(&input, &provided).unwrap();
        keys.push(key);
    }
    let relaxed = GreedyPlanner.plan(&req, &cache, &costs).unwrap();
    assert_eq!(
        cache.cached_versions().unwrap(),
        [(
            original.package.key(),
            [original.package.version.clone()].into()
        )]
        .into()
    );
    assert_eq!(
        relaxed.units[0].action,
        Action::FetchBinary { key: keys[2] }
    );
    assert_eq!(relaxed.units[1].key_input.dependency_keys, [keys[2]]);
    cache
        .store(&original.key, &ArtifactManifest::default())
        .unwrap();
    let exact = GreedyPlanner.plan(&req, &cache, &costs).unwrap();
    assert_eq!(
        exact.units[0].action,
        Action::FetchBinary { key: original.key }
    );
}
