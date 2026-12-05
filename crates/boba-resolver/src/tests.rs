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
                sha256: None,
                download_url: None,
                dependencies,
                features: BTreeMap::new(),
                build: Default::default(),
                language: None,
            },
            Vec::new(),
        )
        .unwrap();
}

fn request(roots: Vec<DependencySpec>) -> ResolveRequest {
    ResolveRequest {
        roots: vec![ResolveRoot {
            package: PackageId {
                source: SourceId::path(".").unwrap(),
                name: "project".parse().unwrap(),
                version: version("0.1.0"),
            },
            dependencies: roots,
            targets: ["x86_64-linux-gnu", "x86_64-windows-msvc", "aarch64-macos"]
                .map(|target| target.parse().unwrap())
                .into(),
        }],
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

fn exact_abi(target: &Target) -> boba_abi::AbiProfile {
    use boba_abi::{AbiProfile, CRuntime, CompilerFamily, CompilerId, CxxStdlib};
    AbiProfile {
        target: target.clone(),
        compiler: CompilerId {
            family: CompilerFamily::Gcc,
            version: version("11.4.0"),
        },
        cxx_stdlib: CxxStdlib::Libstdcxx,
        c_runtime: CRuntime::Glibc {
            min: version("2.35.0"),
        },
        cxx_standard: Some("20".into()),
        build_profile: "release".into(),
        flags: BTreeMap::new(),
    }
}

fn from_source(compile_cost: u32) -> BuildVariant {
    BuildVariant {
        options: BTreeMap::new(),
        compile_cost,
        cached_abis: Vec::new(),
    }
}

#[test]
fn resolvo_prefers_newest_feasible_release() {
    let source = SourceId::default_registry();
    let mut registry = MemoryRegistry::new("resolvo");
    for v in ["1.0.0", "2.0.0"] {
        add(&mut registry, &source, "dep", v, vec![]);
    }
    for (v, req) in [("1.0.0", "=1"), ("2.0.0", ">=2"), ("3.0.0", ">=3")] {
        add(&mut registry, &source, "app", v, vec![dep("dep", req)]);
    }
    let registries = BTreeMap::from([(source, Box::new(registry) as _)]);
    let req = request(vec![dep("app", ">=1")]);
    let lock = ResolvoSolver.solve(&req, &registries).unwrap();
    let target = &req.roots[0].targets[0];
    assert_eq!(graph_version(&lock, target, "app"), Some(version("2.0.0")));
    assert_eq!(graph_version(&lock, target, "dep"), Some(version("2.0.0")));
}

#[test]
fn resolvo_handles_empty_and_infeasible_universes() {
    let source = SourceId::default_registry();
    let registry = MemoryRegistry::new("resolvo");
    let registries = BTreeMap::from([(source, Box::new(registry) as _)]);
    let req = request(vec![]);
    let lock = ResolvoSolver.solve(&req, &registries).unwrap();
    assert_eq!(lock.packages.len(), 1);
    assert!(
        ResolvoSolver
            .solve(&request(vec![dep("app", ">=1")]), &registries)
            .is_err()
    );
}

#[test]
fn exact_solves_dense_conflicts_without_a_false_infeasible() {
    // Reduced conflicts-250 graph: root indexes, then one row per package with
    // ascending releases and child:minmax constraints (major versions only).
    let mut fixture = include_str!("testdata/conflicts.txt").lines();
    let name = |idx: &str| format!("bench-lib{:04}", idx.parse::<usize>().unwrap());
    let roots = fixture
        .next()
        .unwrap()
        .split_whitespace()
        .map(|idx| dep(&name(idx), ">=1.0.0"))
        .collect();
    let source = SourceId::default_registry();
    let mut registry = MemoryRegistry::new("dense conflicts");
    let mut count = 0;
    for (idx, row) in fixture.enumerate() {
        count += 1;
        for (rank, release) in row.split_whitespace().enumerate() {
            let dependencies = release
                .split(',')
                .filter_map(|edge| edge.split_once(':'))
                .map(|(child, bounds)| {
                    let (lo, hi) = bounds.split_at(1);
                    dep(&name(child), &format!(">={lo}.0.0, <={hi}.0.0"))
                })
                .collect();
            add(
                &mut registry,
                &source,
                &format!("bench-lib{idx:04}"),
                &format!("{}.0.0", rank + 1),
                dependencies,
            );
        }
    }
    let mut req = request(roots);
    req.roots[0].targets.truncate(1);
    let abi = exact_abi(&req.roots[0].targets[0]);
    let mut compatible = abi.clone();
    compatible.cxx_standard = Some("17".into());
    let costs: Vec<Vec<_>> = include_str!("testdata/conflicts-costs.txt")
        .lines()
        .map(|row| row.split_whitespace().collect())
        .collect();
    let registries = BTreeMap::from([(source, Box::new(registry) as _)]);
    let lock = ExactSolver {
        abis: std::slice::from_ref(&abi),
        variants: &|_, id| {
            let idx: usize = id
                .name
                .leaf()
                .strip_prefix("bench-lib")
                .unwrap()
                .parse()
                .unwrap();
            let score = costs[idx][id.version.major as usize - 1];
            vec![if score == "r" {
                BuildVariant {
                    options: BTreeMap::from([("boba.language".into(), "c".into())]),
                    compile_cost: 1,
                    cached_abis: vec![compatible.clone()],
                }
            } else {
                from_source(score.parse().unwrap())
            }]
        },
    }
    .solve(&req, &registries)
    .unwrap();
    assert_eq!(lock.packages.len(), count + 1);
    assert!(lock.packages.iter().all(|pkg| pkg.version.major <= 1));
}

#[test]
fn exact_minimizes_miss_cost_before_version_distance() {
    let source = SourceId::default_registry();
    let mut registry = MemoryRegistry::new("exact");
    add(&mut registry, &source, "leaf", "1.0.0", vec![]);
    add(&mut registry, &source, "top", "1.0.0", vec![]);
    add(&mut registry, &source, "top", "2.0.0", vec![]);
    add(
        &mut registry,
        &source,
        "top",
        "3.0.0",
        vec![dep("leaf", "*")],
    );
    let registries: Registries = BTreeMap::from([(source, Box::new(registry) as _)]);
    let req = request(vec![dep("top", "*")]);
    let target = &req.roots[0].targets[0];
    let abis: Vec<_> = req.roots[0].targets.iter().map(exact_abi).collect();
    let solver = ExactSolver {
        abis: &abis,
        variants: &|_, id| vec![from_source(u32::from(id.name.to_string() == "leaf"))],
    };
    let lock = solver.solve(&req, &registries).unwrap();
    assert_eq!(graph_version(&lock, target, "top"), Some(version("2.0.0")));
    assert_eq!(graph_version(&lock, target, "leaf"), None);
    assert_eq!(
        lock.to_string().unwrap(),
        solver
            .solve(&req, &registries)
            .unwrap()
            .to_string()
            .unwrap()
    );
}

#[test]
fn exact_path_optimizes_compatible_suffixes() {
    let source = SourceId::default_registry();
    let mut registry = MemoryRegistry::new("path");
    for v in ["1.0.0", "2.0.0"] {
        add(&mut registry, &source, "head", v, vec![dep("middle", v)]);
        add(&mut registry, &source, "middle", v, vec![dep("tail", v)]);
        add(&mut registry, &source, "tail", v, vec![]);
    }
    let registries = BTreeMap::from([(source, Box::new(registry) as _)]);
    let mut req = request(vec![dep("head", "*")]);
    req.roots[0].targets.truncate(1);
    let solver = ExactSolver {
        abis: &[],
        variants: &|_, id| {
            let cost = match (id.name.leaf(), id.version.major) {
                ("head", 1) => 5,
                ("tail", 2) => 20,
                _ => 0,
            };
            vec![from_source(cost)]
        },
    };
    let prepared = solver.prepare(&req, &registries).unwrap();
    assert_eq!(prepared.features.path_transitions, Some(8));
    assert_eq!(
        solver
            .remaining_features(&prepared)
            .unwrap()
            .path_transitions,
        None
    );
    let (lock, variants) = solver.solve_prepared(prepared).unwrap();
    assert_eq!(variants.len(), 3);
    for name in ["head", "middle", "tail"] {
        assert_eq!(
            graph_version(&lock, &req.roots[0].targets[0], name),
            Some(version("1.0.0"))
        );
    }
    assert_eq!(lock, solver.solve(&req, &registries).unwrap());

    req.roots[0].dependencies.push(dep("tail", "*"));
    let general = solver.prepare(&req, &registries).unwrap();
    assert_eq!(general.features.path_transitions, None);
    let (general, _) = solver.solve_prepared(general).unwrap();
    for name in ["head", "middle", "tail"] {
        assert_eq!(
            graph_version(&general, &req.roots[0].targets[0], name),
            Some(version("1.0.0"))
        );
    }

    req.roots[0].dependencies.truncate(1);
    let missing_variant = ExactSolver {
        variants: &|_, _| Vec::new(),
        ..solver
    };
    let prepared = missing_variant.prepare(&req, &registries).unwrap();
    assert!(matches!(
        missing_variant.solve_prepared(prepared),
        Err(Error::Request(
            "exact solver requires at least one build variant per version"
        ))
    ));
}

#[test]
fn exact_components_match_the_full_model() {
    let source = SourceId::default_registry();
    let mut registry = MemoryRegistry::new("components");
    for name in ["app", "dep", "independent"] {
        for v in ["1.0.0", "2.0.0"] {
            let dependencies = if name == "app" {
                vec![dep("dep", v)]
            } else {
                vec![]
            };
            add(&mut registry, &source, name, v, dependencies);
        }
    }
    let registries = BTreeMap::from([(source, Box::new(registry) as _)]);
    let mut req = request(vec![dep("app", ">=1"), dep("independent", ">=1")]);
    req.roots[0].targets.truncate(1);
    let abi = exact_abi(&req.roots[0].targets[0]);
    let solver = ExactSolver {
        abis: &[abi],
        variants: &|_, id| vec![from_source(id.version.major as u32)],
    };
    let features = solver.model_features(&req, &registries).unwrap();
    assert_eq!(
        (features.candidates, features.variables, features.edges),
        (6, 6, 4)
    );
    assert_eq!(features.binding_edges, 2);
    assert_eq!(features.cost_spread, 1);
    assert_eq!(features.component_variables, [2, 4]);
    assert_eq!(
        solver.solve_decomposed(&req, &registries).unwrap().0,
        solver.solve(&req, &registries).unwrap(),
    );
}

#[test]
fn prepared_exact_subset_replaces_only_selected_components() {
    let source = SourceId::default_registry();
    let mut registry = MemoryRegistry::new("partial components");
    for v in ["1.0.0", "2.0.0"] {
        add(&mut registry, &source, "small", v, vec![]);
        add(&mut registry, &source, "large", v, vec![dep("child", v)]);
        add(&mut registry, &source, "child", v, vec![]);
    }
    let registries = BTreeMap::from([(source, Box::new(registry) as _)]);
    let mut req = request(vec![dep("small", ">=1"), dep("large", ">=1")]);
    req.roots[0].targets.truncate(1);
    let target = &req.roots[0].targets[0];
    let seed = PubGrubSolver.solve(&req, &registries).unwrap();
    let solver = ExactSolver {
        abis: &[],
        variants: &|_, id| vec![from_source(id.version.major as u32)],
    };
    let run = |select: fn(usize, usize) -> bool| {
        solver.solve_prepared_subset(
            &mut solver.prepare(&req, &registries).unwrap(),
            &seed,
            select,
        )
    };
    assert!(run(|_, _| false).unwrap().is_none());
    let mut prepared = solver.prepare(&req, &registries).unwrap();
    let subset = solver
        .solve_prepared_subset(&mut prepared, &seed, |releases, _| releases <= 2)
        .unwrap()
        .unwrap();
    let remaining = solver.remaining_features(&prepared).unwrap();
    assert_eq!(remaining.component_variables, vec![4]);
    assert_eq!(remaining.candidates, 4);
    assert_eq!(remaining.variables, 4);
    assert_eq!(remaining.edges, 3);
    assert_eq!(remaining.binding_edges, 2);
    assert_eq!(remaining.cost_spread, 1);
    assert_eq!(subset.variants.len(), 1);
    assert_eq!(subset.frozen.len(), 1);
    assert_eq!(
        graph_version(&subset.lock, target, "small"),
        Some(version("1.0.0"))
    );
    for name in ["large", "child"] {
        assert_eq!(
            graph_version(&subset.lock, target, name),
            graph_version(&seed, target, name)
        );
    }
    assert_eq!(
        run(|_, _| true).unwrap().unwrap().lock,
        solver.solve_decomposed(&req, &registries).unwrap().0
    );
    let refine = |lock: &Lockfile, frozen: &BTreeSet<_>| {
        solver.refine_prepared(solver.prepare(&req, &registries).unwrap(), lock, frozen)
    };
    let refined = refine(&subset.lock, &subset.frozen).unwrap().unwrap();
    assert_eq!(refined.variants.len(), 2);
    assert_eq!(
        refined.lock,
        solver
            .refine_prepared(prepared, &subset.lock, &subset.frozen)
            .unwrap()
            .unwrap()
            .lock
    );
    assert_eq!(
        refined.lock,
        solver.solve_decomposed(&req, &registries).unwrap().0
    );
    assert!(refine(&refined.lock, &BTreeSet::new()).unwrap().is_none());
    assert!(refine(&refined.lock, &refined.frozen).unwrap().is_none());
    let mut prepared = solver.prepare(&req, &registries).unwrap();
    solver
        .solve_prepared_subset(&mut prepared, &seed, |_, _| true)
        .unwrap();
    assert!(solver.remaining_features(&prepared).is_none());
    let mut invalid = seed.clone();
    invalid.targets.clear();
    assert!(refine(&invalid, &subset.frozen).is_err());
    assert!(
        solver
            .solve_prepared_subset(
                &mut solver.prepare(&req, &registries).unwrap(),
                &invalid,
                |_, _| true
            )
            .is_err()
    );
}

#[test]
fn exact_features_exclude_releases_ruled_out_by_combined_bounds() {
    let source = SourceId::default_registry();
    let mut registry = MemoryRegistry::new("reduced components");
    add(&mut registry, &source, "a", "1.0.0", vec![dep("c", ">=1")]);
    add(&mut registry, &source, "b", "1.0.0", vec![dep("c", "<2")]);
    add(&mut registry, &source, "c", "1.0.0", vec![]);
    add(&mut registry, &source, "c", "2.0.0", vec![dep("d", "=1")]);
    add(&mut registry, &source, "d", "1.0.0", vec![]);
    let registries = BTreeMap::from([(source, Box::new(registry) as _)]);
    let mut req = request(vec![dep("a", "=1"), dep("b", "=1"), dep("d", "=1")]);
    req.roots[0].targets.truncate(1);
    let solver = ExactSolver {
        abis: &[],
        variants: &|_, _| vec![from_source(1)],
    };
    let features = solver.model_features(&req, &registries).unwrap();
    assert_eq!((features.candidates, features.variables), (5, 4));
    assert_eq!(features.binding_edges, 0);
    assert_eq!(features.component_variables, [1, 3]);
    assert_eq!(
        solver.solve_decomposed(&req, &registries).unwrap().0,
        solver.solve(&req, &registries).unwrap(),
    );
    let prepared = solver.prepare(&req, &registries).unwrap();
    assert_eq!(
        solver.solve_prepared(prepared).unwrap(),
        solver.solve_decomposed(&req, &registries).unwrap(),
    );
}

#[test]
fn required_domains_revisit_parents_after_a_dependency_becomes_mandatory() {
    let source = SourceId::default_registry();
    let mut registry = MemoryRegistry::new("required domains");
    add(
        &mut registry,
        &source,
        "a",
        "1.0.0",
        vec![dep("b", "=1"), dep("c", "=1")],
    );
    add(&mut registry, &source, "a", "2.0.0", vec![dep("b", "=2")]);
    add(&mut registry, &source, "b", "1.0.0", vec![]);
    add(&mut registry, &source, "b", "2.0.0", vec![]);
    add(&mut registry, &source, "c", "1.0.0", vec![]);
    add(&mut registry, &source, "c", "2.0.0", vec![]);
    add(&mut registry, &source, "d", "1.0.0", vec![dep("b", "=1")]);
    add(&mut registry, &source, "e", "1.0.0", vec![dep("c", "=2")]);
    add(&mut registry, &source, "e", "2.0.0", vec![]);
    let registries = BTreeMap::from([(source, Box::new(registry) as _)]);
    let mut req = request(vec![dep("a", "*"), dep("d", "*"), dep("e", "*")]);
    req.roots[0].targets.truncate(1);
    let solver = ExactSolver {
        abis: &[],
        variants: &|_, _| vec![from_source(1)],
    };
    let model = solver.prepare(&req, &registries).unwrap();
    assert_eq!(model.features.variables, 5);
    assert_eq!(solver.solve_prepared(model).unwrap().0.packages.len(), 6);
    req.roots[0].dependencies[2] = dep("e", "=1");
    assert!(matches!(
        solver.prepare(&req, &registries),
        Err(Error::Conflict(_))
    ));
}

#[test]
fn prepared_exact_preserves_empty_and_invalid_requests() {
    let registries = Registries::new();
    let mut req = request(Vec::new());
    let solver = ExactSolver {
        abis: &[],
        variants: &|_, _| Vec::new(),
    };
    assert_eq!(
        solver
            .solve_prepared(solver.prepare(&req, &registries).unwrap())
            .unwrap(),
        solver.solve_decomposed(&req, &registries).unwrap(),
    );
    req.roots.clear();
    let prepared = solver.prepare(&req, &registries).unwrap();
    assert!(matches!(
        solver.solve_prepared(prepared),
        Err(Error::Request(_))
    ));
}

#[test]
fn miss_bounds_use_required_domains_and_separate_components() {
    let source = SourceId::default_registry();
    let mut registry = MemoryRegistry::new("miss bounds");
    add(&mut registry, &source, "a", "1.0.0", vec![dep("b", "=2")]);
    add(&mut registry, &source, "a", "2.0.0", vec![dep("b", "=1")]);
    add(&mut registry, &source, "b", "1.0.0", vec![]);
    add(&mut registry, &source, "b", "2.0.0", vec![]);
    add(&mut registry, &source, "c", "1.0.0", vec![]);
    let registries = BTreeMap::from([(source, Box::new(registry) as _)]);
    let variants = |_: &Target, id: &PackageId| {
        vec![from_source(match (id.name.leaf(), id.version.major) {
            ("a", 1) | ("b", 1) => 0,
            ("a", 2) => 3,
            ("b", 2) => 5,
            _ => 2,
        })]
    };
    let solver = ExactSolver {
        abis: &[],
        variants: &variants,
    };
    let mut req = request(vec![dep("a", "*"), dep("c", "*")]);
    req.roots[0].targets.truncate(1);
    let mut events = vec![];
    research::miss_bounds(&solver, &req, &registries, |cheap, lp| {
        events.push((cheap, lp))
    })
    .unwrap();
    assert_eq!(
        events,
        [(0, None), (0, Some(3.0)), (2, None), (0, Some(2.0))]
    );
    let lp = research::miss_relaxation(&solver, &req, &registries).unwrap();
    assert_eq!((lp.estimate, lp.lower_bound), (5.0, 5));
    let support: Vec<_> = lp
        .weights
        .iter()
        .filter(|&(_, weight)| *weight > 0.5)
        .map(|(id, _)| (id.name.leaf(), id.version.major))
        .collect();
    assert_eq!(support, [("a", 2), ("b", 1), ("c", 1)]);
    let a = lp.weights.keys().find(|id| id.name.leaf() == "a").unwrap();
    let preferred = BTreeMap::from([
        (a.key(), version("1.0.0")),
        (
            PackageKey {
                name: "b".parse().unwrap(),
                source: a.source.clone(),
            },
            version("1.0.0"),
        ),
    ]);
    let (repaired, _) = ResolvoSolver
        .solve_preferring(&req, &registries, &preferred)
        .unwrap();
    let target = &req.roots[0].targets[0];
    assert_eq!(
        graph_version(&repaired, target, "a"),
        Some(version("1.0.0"))
    );
    assert_eq!(
        graph_version(&repaired, target, "b"),
        Some(version("2.0.0"))
    );
    let (lock, _) = solver.solve_with_variants(&req, &registries).unwrap();
    assert_eq!(
        graph_version(&lock, &req.roots[0].targets[0], "a"),
        Some(version("2.0.0"))
    );
    req.roots[0].dependencies.clear();
    let empty = research::miss_relaxation(&solver, &req, &registries).unwrap();
    assert!(empty.weights.is_empty());
    assert_eq!((empty.estimate, empty.lower_bound), (0.0, 0));
    research::miss_bounds(&solver, &req, &registries, |_, _| {
        panic!("empty model emitted a bound")
    })
    .unwrap();
    req.roots[0].dependencies = vec![dep("a", "=3")];
    assert!(matches!(
        research::miss_relaxation(&solver, &req, &registries),
        Err(Error::Conflict(_))
    ));
    assert!(matches!(
        research::miss_bounds(&solver, &req, &registries, |_, _| {}),
        Err(Error::Conflict(_))
    ));
}

#[test]
fn exact_optimizes_variants_and_abi_relaxations_before_version_distance() {
    let source = SourceId::default_registry();
    let mut registry = MemoryRegistry::new("exact");
    for v in ["1.0.0", "2.0.0", "3.0.0"] {
        add(&mut registry, &source, "top", v, vec![]);
    }
    let registries: Registries = BTreeMap::from([(source, Box::new(registry) as _)]);
    let mut req = request(vec![dep("top", "*")]);
    req.roots[0].targets.truncate(1);
    let target = &req.roots[0].targets[0];
    let abi = exact_abi(target);
    let mut relaxed = abi.clone();
    relaxed.cxx_standard = Some("17".into());
    let mut incompatible = relaxed.clone();
    incompatible.compiler.version = version("12.0.0");
    let cached = |producer, language: &str| BuildVariant {
        options: BTreeMap::from([
            ("variant".into(), "tuned".into()),
            ("boba.language".into(), language.into()),
        ]),
        compile_cost: 9,
        cached_abis: vec![producer],
    };
    assert!(cached(relaxed.clone(), "c++").cached_abi(&abi).is_none());
    assert!(cached(incompatible.clone(), "c").cached_abi(&abi).is_none());
    let variants = |_: &Target, id: &PackageId| {
        let producer = match id.version.major {
            1 => abi.clone(),
            2 => relaxed.clone(),
            _ => incompatible.clone(),
        };
        vec![from_source(1), cached(producer, "c")]
    };
    let solver = ExactSolver {
        abis: std::slice::from_ref(&abi),
        variants: &variants,
    };
    let (lock, selected) = solver.solve_with_variants(&req, &registries).unwrap();
    assert_eq!(graph_version(&lock, target, "top"), Some(version("1.0.0")));
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].target, *target);
    assert_eq!(selected[0].options["variant"], "tuned");

    let mut bounded = req.clone();
    bounded.roots[0].dependencies = vec![dep("top", ">=2")];
    let (lock, selected) = solver.solve_with_variants(&bounded, &registries).unwrap();
    assert_eq!(graph_version(&lock, target, "top"), Some(version("2.0.0")));
    assert_eq!(selected[0].options["variant"], "tuned");
}

#[test]
fn exact_handles_empty_conflicting_and_unsupported_requests() {
    let source = SourceId::default_registry();
    let mut registry = MemoryRegistry::new("exact");
    add(&mut registry, &source, "top", "1.0.0", vec![]);
    let registries: Registries = BTreeMap::from([(source, Box::new(registry) as _)]);
    let req = request(vec![dep("top", "*")]);
    let abis: Vec<_> = req.roots[0].targets.iter().map(exact_abi).collect();
    let solver = ExactSolver {
        abis: &abis,
        variants: &|_, _| vec![from_source(0)],
    };
    assert_eq!(
        solver
            .solve(&request(vec![]), &registries)
            .unwrap()
            .packages
            .len(),
        1
    );
    assert!(matches!(
        solver.solve(&request(vec![dep("top", "=2")]), &registries),
        Err(Error::Conflict(_))
    ));
    let mut dependency = dep("top", "*");
    dependency.features.push("extra".into());
    assert!(matches!(
        solver.solve(&request(vec![dependency]), &registries),
        Err(Error::Unimplemented(_))
    ));
    assert!(matches!(
        ExactSolver {
            abis: &[],
            variants: &|_, _| vec![BuildVariant {
                cached_abis: vec![abis[0].clone()],
                ..from_source(0)
            }],
        }
        .solve(&req, &registries),
        Err(Error::Request("exact solver requires an ABI per target"))
    ));
    assert!(matches!(
        ExactSolver {
            variants: &|_, _| vec![],
            ..solver
        }
        .solve(&req, &registries),
        Err(Error::Request(
            "exact solver requires at least one build variant per version"
        ))
    ));
}

#[test]
fn exact_ignores_missing_registries_of_out_of_range_releases() {
    let source = SourceId::default_registry();
    let mut missing = dep("unavailable", "*");
    missing.source = SourceId::path("unconfigured").unwrap();
    let mut registry = MemoryRegistry::new("exact");
    add(&mut registry, &source, "top", "1.0.0", vec![]);
    add(
        &mut registry,
        &source,
        "top",
        "2.0.0",
        vec![missing.clone()],
    );
    add(
        &mut registry,
        &source,
        "app",
        "1.0.0",
        vec![dep("top", "=1")],
    );
    add(
        &mut registry,
        &source,
        "other",
        "1.0.0",
        vec![dep("top", ">=1")],
    );
    add(
        &mut registry,
        &source,
        "cap",
        "1.0.0",
        vec![dep("top", "<2")],
    );
    let registries: Registries = BTreeMap::from([(source, Box::new(registry) as _)]);
    let req = request(vec![dep("top", "=1")]);
    let abis: Vec<_> = req.roots[0].targets.iter().map(exact_abi).collect();
    let exact = ExactSolver {
        abis: &abis,
        variants: &|_, _| vec![from_source(0)],
    };
    for solver in [&PubGrubSolver as &dyn Solver, &exact] {
        for req in [
            &req,
            &request(vec![dep("app", "*")]),
            &request(vec![dep("cap", "*"), dep("other", "*")]),
        ] {
            let lock = solver.solve(req, &registries).unwrap_or_else(|error| {
                panic!("{} failed on a pinned release: {error}", solver.name())
            });
            assert_eq!(
                graph_version(&lock, &req.roots[0].targets[0], "top"),
                Some(version("1.0.0"))
            );
        }
        assert!(matches!(
            solver.solve(&request(vec![dep("top", "=2")]), &registries),
            Err(Error::MissingRegistry(source)) if source == missing.source
        ));
    }
}

#[test]
fn exact_ignores_features_of_out_of_range_releases() {
    let source = SourceId::default_registry();
    let mut registry = MemoryRegistry::new("exact");
    add(&mut registry, &source, "top", "1.0.0", vec![]);
    add(
        &mut registry,
        &source,
        "app",
        "1.0.0",
        vec![dep("top", "=1")],
    );
    add(
        &mut registry,
        &source,
        "other",
        "1.0.0",
        vec![dep("top", ">=1")],
    );
    let mut needs_feature = dep("top", "=2");
    needs_feature.features.push("extra".into());
    add(
        &mut registry,
        &source,
        "other",
        "2.0.0",
        vec![needs_feature],
    );
    add(
        &mut registry,
        &source,
        "other-pin",
        "1.0.0",
        vec![dep("other", "=1")],
    );
    registry
        .add(
            PackageSummary {
                id: PackageId {
                    source: source.clone(),
                    name: "top".parse().unwrap(),
                    version: version("2.0.0"),
                },
                checksum: Digest::of(b""),
                sha256: None,
                download_url: None,
                dependencies: Vec::new(),
                features: BTreeMap::from([("extra".into(), vec![])]),
                build: Default::default(),
                language: None,
            },
            Vec::new(),
        )
        .unwrap();
    let registries: Registries = BTreeMap::from([(source, Box::new(registry) as _)]);
    let req = request(vec![dep("top", "=1")]);
    let abis: Vec<_> = req.roots[0].targets.iter().map(exact_abi).collect();
    let solver = ExactSolver {
        abis: &abis,
        variants: &|_, _| vec![from_source(0)],
    };
    for req in [req, request(vec![dep("app", "*")])] {
        let lock = solver.solve(&req, &registries).unwrap();
        assert_eq!(
            graph_version(&lock, &req.roots[0].targets[0], "top"),
            Some(version("1.0.0"))
        );
    }
    assert!(matches!(
        solver.solve(&request(vec![dep("top", "*")]), &registries),
        Err(Error::Unimplemented("exact resolution with features"))
    ));
    let intersected = request(vec![
        dep("app", "*"),
        dep("other-pin", "*"),
        dep("other", "*"),
    ]);
    for solver in [&PubGrubSolver as &dyn Solver, &solver] {
        let lock = solver
            .solve(&intersected, &registries)
            .unwrap_or_else(|error| panic!("{}: {error}", solver.name()));
        assert_eq!(
            graph_version(&lock, &intersected.roots[0].targets[0], "top"),
            Some(version("1.0.0"))
        );
    }
    let feature_request = request(vec![dep("other", "=2")]);
    assert!(PubGrubSolver.solve(&feature_request, &registries).is_ok());
    assert!(matches!(
        solver.solve(&feature_request, &registries),
        Err(Error::Unimplemented("exact resolution with features"))
    ));
}

#[test]
fn unifies_features_by_target_and_backtracks_when_a_version_lacks_one() {
    let source = SourceId::default_registry();
    let mut registry = MemoryRegistry::new("test");
    add(&mut registry, &source, "leaf", "1.0.0", vec![]);
    add(&mut registry, &source, "lib", "2.0.0", vec![]);
    let mut optional = dep("leaf", "*");
    optional.optional = true;
    registry
        .add(
            PackageSummary {
                id: PackageId {
                    name: "lib".parse().unwrap(),
                    version: version("1.0.0"),
                    source: source.clone(),
                },
                checksum: Digest::of(b""),
                sha256: None,
                download_url: None,
                dependencies: vec![optional],
                features: BTreeMap::from([
                    ("default".into(), vec!["plain".into()]),
                    ("plain".into(), vec![]),
                    ("extra".into(), vec!["plain".into(), "dep:leaf".into()]),
                ]),
                build: Default::default(),
                language: None,
            },
            Vec::new(),
        )
        .unwrap();
    let mut always = dep("lib", "^1");
    always.default_features = false;
    let mut unix = dep("lib", "*");
    unix.default_features = false;
    unix.features.push("extra".into());
    unix.cfg = Some("cfg(unix)".parse().unwrap());
    let mut linux = dep("lib", "*");
    linux.cfg = Some("cfg(target_os = \"linux\")".parse().unwrap());
    let mut req = request(vec![always, unix, linux]);
    let registries = Registries::from([(source, Box::new(registry) as Box<dyn Registry>)]);
    let lock = PubGrubSolver.solve(&req, &registries).unwrap();
    let package = lock
        .packages
        .iter()
        .find(|p| p.name.to_string() == "lib")
        .unwrap();
    for target in &lock.targets {
        let enabled: Vec<_> = package
            .features
            .iter()
            .filter(|(_, uses)| uses.contains(target))
            .map(|(name, _)| name.as_str())
            .collect();
        assert_eq!(
            enabled,
            match target.os {
                boba_core::Os::Linux => vec!["default", "extra", "plain"],
                boba_core::Os::Macos => vec!["extra", "plain"],
                _ => vec![],
            }
        );
        assert_eq!(
            graph_version(&lock, target, "leaf").is_some(),
            target.os != boba_core::Os::Windows
        );
    }
    let encoded = lock.to_string().unwrap();
    assert_eq!(
        Lockfile::from_str(&encoded).unwrap().to_string().unwrap(),
        encoded
    );
    req.roots[0].dependencies.remove(0);
    let lock = PubGrubSolver.solve(&req, &registries).unwrap();
    let linux = "x86_64-linux-gnu".parse().unwrap();
    assert_eq!(graph_version(&lock, &linux, "lib"), Some(version("1.0.0")));
    req.roots[0].dependencies[0].features = vec!["unknown".into()];
    assert!(matches!(
        PubGrubSolver.solve(&req, &registries),
        Err(Error::Conflict(_))
    ));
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
    registries.insert(leaf.source.clone(), Box::new(foreign));
    let mut req = request(vec![dep("top", "*")]);
    let solver: &dyn Solver = &PubGrubSolver;
    let lock = solver.solve(&req, &registries).unwrap();
    assert_eq!(
        graph_version(&lock, &req.roots[0].targets[0], "leaf"),
        Some(version("1.2.0"))
    );
    assert_eq!(
        lock.graph_for(&req.roots[0].targets[0])
            .unwrap()
            .edges
            .len(),
        5
    );
    req.policy = VersionPolicy::Minimal;
    let lock = solver.solve(&req, &registries).unwrap();
    assert_eq!(
        graph_version(&lock, &req.roots[0].targets[0], "leaf"),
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
    req.policy = VersionPolicy::PreferVersions(
        [(
            dep_key(&leaf),
            [version("1.0.0"), version("1.1.0"), version("9.0.0")].into(),
        )]
        .into(),
    );
    let lock = solver.solve(&req, &registries).unwrap();
    assert_eq!(
        graph_version(&lock, &req.roots[0].targets[0], "leaf"),
        Some(version("1.1.0"))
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
        graph_version(&lock, &req.roots[0].targets[0], "common"),
        Some(version("2.0.0"))
    );
    assert_eq!(
        graph_version(&lock, &req.roots[0].targets[1], "common"),
        Some(version("1.0.0"))
    );
    assert_eq!(
        graph_version(&lock, &req.roots[0].targets[2], "common"),
        Some(version("2.0.0"))
    );
    assert!(graph_version(&lock, &req.roots[0].targets[0], "win-extra").is_none());
    assert!(graph_version(&lock, &req.roots[0].targets[1], "win-extra").is_some());
    let root = lock
        .packages
        .iter()
        .find(|pkg| pkg.source == req.roots[0].package.source)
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
    req.roots[0].targets.reverse();
    req.roots[0].dependencies.reverse();
    assert_eq!(
        PubGrubSolver
            .solve(&req, &registries)
            .unwrap()
            .to_string()
            .unwrap(),
        text
    );

    req.policy = VersionPolicy::PreferLocked;
    req.locked = Some(lock);
    req.roots[0]
        .dependencies
        .retain(|dep| dep.name.to_string() != "win-extra");
    let updated = PubGrubSolver.solve(&req, &registries).unwrap();
    let windows = "x86_64-windows-msvc".parse().unwrap();
    assert_eq!(
        graph_version(&updated, &windows, "common"),
        Some(version("1.0.0"))
    );
    assert!(graph_version(&updated, &windows, "win-extra").is_none());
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
