use std::{collections::BTreeMap, env, error::Error, fs, time::Instant};

use boba_abi::{AbiProfile, CRuntime, CompilerFamily, CompilerId, CxxStdlib};
use boba_cache::{ArtifactManifest, BinaryCache, BuildKey, BuildKeyInput};
use boba_core::{PackageId, SourceId, Version};
use boba_manifest::Manifest;
use boba_planner::{BuildConfig, CostModel, JointPlanner, PlanRequest, PlannedUnit};
use boba_registry::LocalRegistry;
use boba_resolver::{
    BuildVariant, ExactSolver, PubGrubSolver, Registries, ResolveRequest, ResolveRoot, Solver,
    VersionPolicy,
};
use serde::Deserialize;

#[path = "joint_bench/lns.rs"]
mod lns;
#[path = "joint_bench/resolvo.rs"]
mod resolvo;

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
    const MODES: &str = "expected pubgrub, exact, lns, guided-lns, or resolvo";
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
    let started = Instant::now();
    if mode == "resolvo" {
        let resolution = resolvo::lock(&request.roots[0], &registry)?;
        let mut variants = BTreeMap::new();
        let mut configs = BTreeMap::new();
        for package in &resolution.lock.packages {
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
                    lock: &resolution.lock,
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
            resolution.encoding_nanos,
            resolution.solve_nanos,
            resolution.releases,
            resolution.requirements
        );
        println!("{}", serde_json::to_string(&variants)?);
        print!("{}", lock.to_string()?);
        return Ok(());
    }
    let guided_seed = if mode == "guided-lns" {
        Some(resolvo::lock(&request.roots[0], &registry)?.lock)
    } else {
        None
    };
    let registries: Registries = BTreeMap::from([(source.clone(), Box::new(registry) as _)]);
    let (lock, variants) = match mode.as_str() {
        "guided-lns" => lns::search(
            &request.roots[0],
            &registries,
            guided_seed.ok_or("missing Resolvo seed")?,
            &model,
            &abi,
            lns::Budget {
                started,
                seconds: args
                    .next()
                    .ok_or("expected LNS budget in seconds")?
                    .parse()?,
                strategy: lns::Strategy::CostGuided,
            },
        )?,
        "pubgrub" | "lns" => {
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
            request.policy = VersionPolicy::PreferVersions(preferences);
            let cached = PubGrubSolver.solve(&request, &registries)?;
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
            if mode == "lns" {
                let seconds = args
                    .next()
                    .ok_or("expected LNS budget in seconds")?
                    .parse()?;
                let seed = args.next().ok_or("expected LNS seed")?.parse()?;
                lns::search(
                    &request.roots[0],
                    &registries,
                    lock,
                    &model,
                    &abi,
                    lns::Budget {
                        started,
                        seconds,
                        strategy: lns::Strategy::Random(seed),
                    },
                )?
            } else {
                (lock, BTreeMap::new())
            }
        }
        "exact" => {
            let (lock, variants) = ExactSolver {
                abis: std::slice::from_ref(&abi),
                variants: &|_, id| {
                    model
                        .entries(id)
                        .iter()
                        .map(|entry| entry.variant(&abi))
                        .collect()
                },
            }
            .solve_with_variants(&request, &registries)?;
            (
                lock,
                variants
                    .into_iter()
                    .map(|choice| {
                        Ok((
                            choice.package.name.to_string(),
                            choice
                                .options
                                .get("variant")
                                .ok_or("missing variant name")?
                                .clone(),
                        ))
                    })
                    .collect::<Result<_, Box<dyn Error>>>()?,
            )
        }
        _ => return Err(MODES.into()),
    };
    println!("{}", started.elapsed().as_nanos());
    println!("{}", serde_json::to_string(&variants)?);
    print!("{}", lock.to_string()?);
    Ok(())
}
