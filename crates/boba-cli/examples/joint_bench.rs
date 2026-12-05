use std::{
    collections::BTreeMap,
    env,
    error::Error,
    fs,
    io::{self, Write},
    time::{Duration, Instant},
};

use boba_abi::{AbiProfile, CRuntime, CompilerFamily, CompilerId, CxxStdlib};
use boba_cache::{ArtifactManifest, BinaryCache, BuildKey, BuildKeyInput};
use boba_cli::joint_search as lns;
use boba_core::{PackageId, SourceId, Version};
use boba_lockfile::Lockfile;
use boba_manifest::Manifest;
use boba_planner::{BuildConfig, CostModel, JointPlanner, PlanRequest, PlannedUnit};
use boba_registry::LocalRegistry;
use boba_resolver::{
    BuildVariant, ExactSolver, PubGrubSolver, Registries, ResolveRequest, ResolveRoot,
    ResolvoSolver, Solver, VersionPolicy,
};
use serde::Deserialize;

#[derive(Clone, Deserialize)]
struct Entry {
    name: String,
    c_only: bool,
    cost: u32,
    cached_abis: Vec<Profile>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Profile {
    Exact,
    AlternateCxx,
    IncompatibleCompiler,
}

impl Entry {
    fn options(&self) -> BTreeMap<String, String> {
        BTreeMap::from([
            ("variant".into(), self.name.clone()),
            (
                "boba.language".into(),
                if self.c_only { "c" } else { "c++" }.into(),
            ),
        ])
    }

    fn variant(&self, abi: &AbiProfile) -> BuildVariant {
        BuildVariant {
            options: self.options(),
            compile_cost: self.cost,
            cached_abis: self
                .cached_abis
                .iter()
                .map(|profile| {
                    let mut provided = abi.clone();
                    match profile {
                        Profile::Exact => {}
                        Profile::AlternateCxx => provided.cxx_standard = Some("17".into()),
                        Profile::IncompatibleCompiler => {
                            provided.compiler.version = Version::new(12, 0, 0)
                        }
                    }
                    provided
                })
                .collect(),
        }
    }
}

struct Model(BTreeMap<String, BTreeMap<Version, Vec<Entry>>>);

impl Model {
    fn entries(&self, package: &PackageId) -> &[Entry] {
        self.0
            .get(&package.name.to_string())
            .and_then(|versions| versions.get(&package.version))
            .map_or(&[], Vec::as_slice)
    }

    fn best_entry(&self, package: &PackageId, abi: &AbiProfile) -> Result<&Entry, Box<dyn Error>> {
        self.entries(package)
            .iter()
            .min_by_key(|entry| {
                let variant = entry.variant(abi);
                match variant.cached_abi(abi) {
                    Some(producer) => (0, producer != abi, variant.options),
                    None => (entry.cost, false, variant.options),
                }
            })
            .ok_or_else(|| "no build variant".into())
    }
}

impl BinaryCache for Model {
    fn lookup(&self, _: &BuildKey) -> Result<Option<ArtifactManifest>, boba_cache::Error> {
        Ok(None)
    }

    fn store(&self, _: &BuildKey, _: &ArtifactManifest) -> Result<(), boba_cache::Error> {
        Err(boba_cache::Error::Schema(0))
    }

    fn compatible_key(
        &self,
        input: &BuildKeyInput,
        abi: &AbiProfile,
        _: bool,
    ) -> Result<Option<BuildKey>, boba_cache::Error> {
        let Some(entry) = self
            .entries(&input.package)
            .iter()
            .find(|entry| input.options.get("option.variant") == Some(&entry.name))
        else {
            return Ok(None);
        };
        let variant = entry.variant(abi);
        Ok(variant.cached_abi(abi).map(|producer| {
            let mut cached = input.clone();
            cached.abi_fingerprint = producer.fingerprint();
            BuildKey::compute(&cached)
        }))
    }
}

struct UnitCost;

impl CostModel for UnitCost {
    fn compile_cost(&self, _: &PlannedUnit) -> u64 {
        1
    }
}

impl CostModel for Model {
    fn compile_cost(&self, unit: &PlannedUnit) -> u64 {
        self.entries(&unit.package)
            .iter()
            .find(|entry| unit.config.options.get("variant") == Some(&entry.name))
            .map_or(0, |entry| u64::from(entry.cost))
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    const MODES: &str = "expected pubgrub, exact, lns, guided-lns, hybrid, auto, auto-guided, resolvo, bounds, core, warm, or lp";
    let started = Instant::now();
    let profile = env::var_os("BOBA_BENCH_PROFILE").is_some();
    let mut args = env::args().skip(1);
    let mode = args.next().ok_or(MODES)?;
    let manifest = Manifest::from_path("boba.toml")?;
    let registry = LocalRegistry::open("registry")?;
    let source = registry.source().clone();
    let target = manifest.package.targets.first().ok_or("no target")?.clone();
    let mut dependencies = manifest.dependencies();
    for dep in &mut dependencies {
        dep.source = source.clone();
    }
    let mut request = ResolveRequest {
        roots: vec![ResolveRoot {
            package: PackageId {
                source: SourceId::path(".")?,
                name: manifest.package.name,
                version: manifest.package.version,
            },
            dependencies,
            targets: vec![target.clone()],
        }],
        locked: None,
        policy: VersionPolicy::Newest,
    };
    let model = Model(serde_json::from_slice(&fs::read("costs.json")?)?);
    if profile {
        eprintln!("project inputs {:.6}s", started.elapsed().as_secs_f64());
    }
    let abi = AbiProfile {
        target: target.clone(),
        compiler: CompilerId {
            family: CompilerFamily::Gcc,
            version: Version::new(11, 4, 0),
        },
        cxx_stdlib: CxxStdlib::Libstdcxx,
        c_runtime: CRuntime::Glibc {
            min: Version::new(2, 35, 0),
        },
        cxx_standard: Some("20".into()),
        build_profile: "release".into(),
        flags: BTreeMap::new(),
    };
    let registries: Registries = BTreeMap::from([(source.clone(), Box::new(registry) as _)]);
    if mode == "resolvo" {
        let (lock, stats) = ResolvoSolver.solve_with_stats(&request, &registries)?;
        let mut variants = BTreeMap::new();
        let mut configs = BTreeMap::new();
        for package in &lock.packages {
            if package.source != source {
                continue;
            }
            let id = PackageId {
                name: package.name.clone(),
                version: package.version.clone(),
                source: package.source.clone(),
            };
            let entry = model.best_entry(&id, &abi)?;
            configs.insert(
                id.key(),
                vec![BuildConfig {
                    profile: "release".into(),
                    options: entry.options(),
                }],
            );
            variants.insert(id.name.to_string(), entry.name.clone());
        }
        let lock = JointPlanner
            .choose(
                [PlanRequest {
                    lock: &lock,
                    target,
                    abi,
                    configs,
                }],
                &model,
                &model,
            )?
            .ok_or("no Resolvo lock to plan")?;
        println!(
            "{} {} {} {} {}",
            started.elapsed().as_nanos(),
            stats.encoding.as_nanos(),
            stats.solving.as_nanos(),
            stats.releases,
            stats.requirements
        );
        println!("{}", serde_json::to_string(&variants)?);
        print!("{}", lock.to_string()?);
        return Ok(());
    }
    let guided_seed = if mode == "guided-lns" {
        Some(ResolvoSolver.solve(&request, &registries)?)
    } else {
        None
    };
    let variants_for = |id: &PackageId| {
        model
            .entries(id)
            .iter()
            .map(|entry| entry.variant(&abi))
            .collect()
    };
    if mode == "bounds" {
        ExactSolver {
            abis: std::slice::from_ref(&abi),
            variants: &|_, id| variants_for(id),
        }
        .miss_bounds(&request, &registries, |cheap, lp| match lp {
            Some(value) => println!("lp {value}"),
            None => println!("cheap {cheap}"),
        })?;
        println!("done");
        return Ok(());
    }
    if mode == "features" {
        let extract = Instant::now();
        let features = ExactSolver {
            abis: std::slice::from_ref(&abi),
            variants: &|_, id| variants_for(id),
        }
        .model_features(&request, &registries)?;
        println!(
            "{}",
            serde_json::json!({
                "candidates": features.candidates, "variables": features.variables,
                "edges": features.edges, "binding_edges": features.binding_edges,
                "spread": features.cost_spread,
                "components": features.component_variables, "seconds": extract.elapsed().as_secs_f64()
            })
        );
        return Ok(());
    }
    let (lock, variants) = match mode.as_str() {
        "guided-lns" => lns::search(
            &request.roots[0],
            &registries,
            guided_seed.ok_or("missing Resolvo seed")?,
            &variants_for,
            Some(&abi),
            lns::Budget {
                started,
                seconds: args
                    .next()
                    .ok_or("expected LNS budget in seconds")?
                    .parse()?,
                strategy: lns::Strategy::CostGuided,
                deterministic: false,
            },
        )?,
        "pubgrub" | "lns" | "hybrid" | "auto" | "auto-guided" | "core" | "warm" | "lp" => {
            let baseline = Instant::now();
            let seed = if matches!(mode.as_str(), "hybrid" | "auto" | "auto-guided") {
                lns::fallback_seed(&request, &registries).ok()
            } else {
                None
            };
            let pubgrub_baseline = || -> Result<Lockfile, Box<dyn Error>> {
                let newest = PubGrubSolver.solve(&request, &registries)?;
                let mut preferences = BTreeMap::new();
                let mut configs = BTreeMap::new();
                for (name, entries) in &model.0 {
                    let key = PackageId {
                        name: name.parse()?,
                        source: source.clone(),
                        version: Version::new(0, 0, 0),
                    }
                    .key();
                    preferences.insert(
                        key.clone(),
                        entries
                            .iter()
                            .filter(|(_, variants)| {
                                variants.iter().any(|entry| !entry.cached_abis.is_empty())
                            })
                            .map(|(v, _)| v.clone())
                            .collect(),
                    );
                    let default = entries
                        .values()
                        .next()
                        .and_then(|v| v.first())
                        .ok_or("no default variant")?;
                    configs.insert(
                        key,
                        vec![BuildConfig {
                            profile: "release".into(),
                            options: default.options(),
                        }],
                    );
                }
                let mut cached_request = request.clone();
                cached_request.policy = VersionPolicy::PreferVersions(preferences);
                let cached = PubGrubSolver.solve(&cached_request, &registries)?;
                let lock = if newest == cached {
                    newest
                } else {
                    JointPlanner
                        .choose(
                            [&newest, &cached].map(|lock| PlanRequest {
                                lock,
                                target: target.clone(),
                                abi: abi.clone(),
                                configs: configs.clone(),
                            }),
                            &model,
                            &UnitCost,
                        )?
                        .ok_or("no candidate")?
                        .clone()
                };
                Ok(lock)
            };
            let lock = match &seed {
                Some(seed) => seed.clone(),
                None => pubgrub_baseline()?,
            };
            if matches!(
                mode.as_str(),
                "hybrid" | "auto" | "auto-guided" | "core" | "warm" | "lp"
            ) {
                let seconds = args.next().ok_or("expected optimization budget")?.parse()?;
                println!("fallback {}", serde_json::to_string(&lock.to_string()?)?);
                io::stdout().flush()?;
                if profile {
                    eprintln!("baseline {:.6}s", baseline.elapsed().as_secs_f64());
                }
                if started.elapsed() >= Duration::from_secs(seconds) {
                    println!("fallback-reason \"baseline exhausted the optimization budget\"");
                    return Ok(());
                }
                let exact = ExactSolver {
                    abis: std::slice::from_ref(&abi),
                    variants: &|_, id| variants_for(id),
                };
                let prepared = if matches!(mode.as_str(), "auto" | "auto-guided") {
                    let extract = Instant::now();
                    let model = exact.prepare(&request, &registries)?;
                    let (choice, reason) = lns::auto_choice(&model.features, seconds);
                    if profile {
                        eprintln!("features {:.6}s", extract.elapsed().as_secs_f64());
                    }
                    println!(
                        "decision {} {reason}",
                        if choice { "exact" } else { "hybrid" }
                    );
                    io::stdout().flush()?;
                    Some((choice, model))
                } else {
                    None
                };
                let result = if let Some((true, model)) = prepared {
                    let solve = Instant::now();
                    let result = exact.solve_prepared(model).map_err(Into::into);
                    if profile {
                        eprintln!("prepared exact {:.6}s", solve.elapsed().as_secs_f64());
                    }
                    result
                } else if let Some((false, model)) =
                    prepared.filter(|_| mode == "auto" && seed.is_some())
                {
                    lns::auto_hybrid(
                        &request,
                        &registries,
                        &variants_for,
                        Some(&abi),
                        lns::Budget {
                            started,
                            seconds,
                            strategy: lns::Strategy::Core,
                            deterministic: true,
                        },
                        (lock.clone(), model),
                        |lock, variants| {
                            println!(
                                "incumbent {}",
                                serde_json::to_string(&(
                                    variant_names(variants)?,
                                    lock.to_string()?
                                ))?
                            );
                            io::stdout().flush()?;
                            Ok(())
                        },
                    )
                    .map(|result| {
                        if result.proven {
                            println!("proof exact");
                        }
                        (result.lock, result.variants)
                    })
                } else if mode == "lp" {
                    lns::lp_seed(&request, &registries, &variants_for, &abi).and_then(
                        |(seed, lp)| {
                            println!("lp-bound {} {}", lp.estimate, lp.lower_bound);
                            lns::search(
                                &request.roots[0],
                                &registries,
                                seed,
                                &variants_for,
                                Some(&abi),
                                lns::Budget {
                                    started,
                                    seconds,
                                    strategy: lns::Strategy::Lp(lp),
                                    deterministic: true,
                                },
                            )
                        },
                    )
                } else if matches!(mode.as_str(), "core" | "warm") {
                    let seed: Result<Lockfile, Box<dyn Error>> = (|| {
                        if mode != "warm" {
                            return Ok(ResolvoSolver.solve(&request, &registries)?);
                        }
                        let previous = Lockfile::from_str(&fs::read_to_string("previous.lock")?)?;
                        request.policy = VersionPolicy::PreferLocked;
                        request.locked = Some(previous);
                        Ok(PubGrubSolver.solve(&request, &registries)?)
                    })();
                    seed.and_then(|seed| {
                        lns::search(
                            &request.roots[0],
                            &registries,
                            seed,
                            &variants_for,
                            Some(&abi),
                            lns::Budget {
                                started,
                                seconds,
                                strategy: match mode.as_str() {
                                    "core" => lns::Strategy::Core,
                                    _ => lns::Strategy::CostGuided,
                                },
                                deterministic: true,
                            },
                        )
                    })
                } else {
                    lns::hybrid(
                        &request,
                        &registries,
                        &variants_for,
                        Some(&abi),
                        lns::Budget {
                            started,
                            seconds,
                            strategy: if mode == "auto" {
                                lns::Strategy::Core
                            } else {
                                lns::Strategy::CostGuided
                            },
                            deterministic: true,
                        },
                        seed,
                    )
                };
                match result {
                    Ok(result) => result,
                    Err(error) => {
                        println!(
                            "fallback-reason {}",
                            serde_json::to_string(&error.to_string())?
                        );
                        (lock, Vec::new())
                    }
                }
            } else if mode == "lns" {
                let seconds = args
                    .next()
                    .ok_or("expected LNS budget in seconds")?
                    .parse()?;
                let seed = args.next().ok_or("expected LNS seed")?.parse()?;
                lns::search(
                    &request.roots[0],
                    &registries,
                    lock,
                    &variants_for,
                    Some(&abi),
                    lns::Budget {
                        started,
                        seconds,
                        strategy: lns::Strategy::Random(seed),
                        deterministic: false,
                    },
                )?
            } else {
                (lock, Vec::new())
            }
        }
        "exact" => ExactSolver {
            abis: std::slice::from_ref(&abi),
            variants: &|_, id| variants_for(id),
        }
        .solve_with_variants(&request, &registries)?,
        _ => return Err(MODES.into()),
    };
    println!("{}", started.elapsed().as_nanos());
    println!("{}", serde_json::to_string(&variant_names(&variants)?)?);
    print!("{}", lock.to_string()?);
    Ok(())
}

fn variant_names(
    variants: &[boba_resolver::SelectedVariant],
) -> Result<BTreeMap<String, &str>, Box<dyn Error>> {
    variants
        .iter()
        .map(|choice| {
            let name = choice
                .options
                .get("variant")
                .ok_or("missing variant name")?;
            Ok((choice.package.name.to_string(), name.as_str()))
        })
        .collect()
}
