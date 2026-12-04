use super::*;
use boba_core::{Digest, VersionReq};
use boba_registry::MemoryRegistry;

fn version(v: &str) -> Version {
    v.parse().unwrap()
}

fn dep(name: &str, req: &str) -> DependencySpec {
    DependencySpec {
        name: name.parse().unwrap(),
        source: SourceId::default_registry(),
        req: req.parse::<VersionReq>().unwrap(),
        cfg: None,
        features: Vec::new(),
        optional: false,
        default_features: true,
    }
}

fn add(
    registry: &mut MemoryRegistry,
    source: &SourceId,
    name: &str,
    v: &str,
    dependencies: Vec<DependencySpec>,
) {
    registry
        .add(
            PackageSummary {
                id: PackageId {
                    source: source.clone(),
                    name: name.parse().unwrap(),
                    version: version(v),
                },
                checksum: Digest::of(b""),
                dependencies,
                features: BTreeMap::new(),
                build: Default::default(),
            },
            Vec::new(),
        )
        .unwrap();
}

fn request(roots: Vec<DependencySpec>) -> ResolveRequest {
    ResolveRequest {
        root: PackageId {
            source: SourceId::path(".").unwrap(),
            name: "project".parse().unwrap(),
            version: version("0.1.0"),
        },
        roots,
        targets: ["x86_64-linux-gnu", "x86_64-windows-msvc", "aarch64-macos"]
            .map(|target| target.parse().unwrap())
            .into(),
        locked: None,
        policy: VersionPolicy::Newest,
    }
}

fn graph_version(lock: &Lockfile, target: &Target, name: &str) -> Option<Version> {
    lock.graph_for(target)
        .unwrap()
        .packages
        .into_iter()
        .find(|pkg| pkg.name.to_string() == name)
        .map(|pkg| pkg.version.clone())
}

#[test]
fn solves_cross_registry_diamond_and_respects_version_policies() {
    let base = SourceId::default_registry();
    let other = "registry+boba+https://other.example/".parse().unwrap();
    let mut main = MemoryRegistry::new("main");
    let mut foreign = MemoryRegistry::new("other");
    let mut leaf = dep("leaf", "^1");
    leaf.source = other;
    add(&mut main, &base, "left", "1.0.0", vec![leaf.clone()]);
    add(
        &mut main,
        &base,
        "top",
        "1.0.0",
        vec![dep("left", "*"), dep("right", "*")],
    );
    leaf.req = ">=1.1, <2".parse().unwrap();
    add(&mut main, &base, "right", "1.0.0", vec![leaf.clone()]);
    add(&mut main, &base, "leaf", "1.9.0", Vec::new());
    for v in ["1.0.0", "1.1.0", "1.2.0", "1.3.0-beta.1"] {
        add(&mut foreign, &leaf.source, "leaf", v, Vec::new());
    }
    let mut registries = Registries::new();
    registries.insert(base, Box::new(main));
    registries.insert(leaf.source, Box::new(foreign));
    let mut req = request(vec![dep("top", "*")]);
    let solver: &dyn Solver = &PubGrubSolver;
    let lock = solver.solve(&req, &registries).unwrap();
    assert_eq!(
        graph_version(&lock, &req.targets[0], "leaf"),
        Some(version("1.2.0"))
    );
    assert_eq!(lock.graph_for(&req.targets[0]).unwrap().edges.len(), 5);
    req.policy = VersionPolicy::Minimal;
    let lock = solver.solve(&req, &registries).unwrap();
    assert_eq!(
        graph_version(&lock, &req.targets[0], "leaf"),
        Some(version("1.1.0"))
    );
    req.policy = VersionPolicy::PreferLocked;
    req.locked = Some(lock.clone());
    assert_eq!(
        solver
            .solve(&req, &registries)
            .unwrap()
            .to_string()
            .unwrap(),
        lock.to_string().unwrap()
    );
}

#[test]
fn merges_target_forks_and_preserves_declared_cfg() {
    let source = SourceId::default_registry();
    let mut registry = MemoryRegistry::new("main");
    add(&mut registry, &source, "common", "1.0.0", Vec::new());
    add(&mut registry, &source, "common", "2.0.0", Vec::new());
    add(
        &mut registry,
        &source,
        "win-extra",
        "1.0.0",
        vec![dep("common", "=1.0.0")],
    );
    let mut win = dep("win-extra", "*");
    win.cfg = Some("cfg(windows)".parse().unwrap());
    let mut optional = dep("missing", "*");
    optional.optional = true;
    let mut req = request(vec![dep("common", "*"), win, optional]);
    let mut registries = Registries::new();
    registries.insert(source, Box::new(registry));
    let lock = PubGrubSolver.solve(&req, &registries).unwrap();
    assert_eq!(
        graph_version(&lock, &req.targets[0], "common"),
        Some(version("2.0.0"))
    );
    assert_eq!(
        graph_version(&lock, &req.targets[1], "common"),
        Some(version("1.0.0"))
    );
    assert_eq!(
        graph_version(&lock, &req.targets[2], "common"),
        Some(version("2.0.0"))
    );
    assert!(graph_version(&lock, &req.targets[0], "win-extra").is_none());
    assert!(graph_version(&lock, &req.targets[1], "win-extra").is_some());
    let root = lock
        .packages
        .iter()
        .find(|pkg| pkg.source == req.root.source)
        .unwrap();
    let win = root
        .dependencies
        .iter()
        .find(|edge| edge.name.to_string() == "win-extra")
        .unwrap();
    assert_eq!(
        win.cfg.as_ref().unwrap().to_string(),
        "cfg(target_family = \"windows\")"
    );
    let text = lock.to_string().unwrap();
    req.targets.reverse();
    req.roots.reverse();
    assert_eq!(
        PubGrubSolver
            .solve(&req, &registries)
            .unwrap()
            .to_string()
            .unwrap(),
        text
    );
}

#[test]
fn reports_target_conflicts_and_handles_empty_projects() {
    let source = SourceId::default_registry();
    let mut registry = MemoryRegistry::new("main");
    add(&mut registry, &source, "common", "1.0.0", Vec::new());
    add(
        &mut registry,
        &source,
        "left",
        "1.0.0",
        vec![dep("common", "^1")],
    );
    add(
        &mut registry,
        &source,
        "right",
        "1.0.0",
        vec![dep("common", "^2")],
    );
    let mut registries = Registries::new();
    registries.insert(source, Box::new(registry));
    let req = request(vec![dep("left", "*"), dep("right", "*")]);
    let error = PubGrubSolver.solve(&req, &registries).unwrap_err();
    assert!(
        matches!(error, Error::Conflict(message) if message.contains("right") && message.contains("common") && message.contains("aarch64-macos"))
    );
    let request = request(Vec::new());
    let lock = PubGrubSolver.solve(&request, &Registries::new()).unwrap();
    assert_eq!(lock.packages.len(), 1);
    assert!(lock.packages[0].checksum.is_none());
    assert!(lock.packages[0].dependencies.is_empty());
}
