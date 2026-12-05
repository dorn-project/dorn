use std::{collections::BTreeMap, env, error::Error, fs, time::Instant};

use boba_abi::{AbiProfile, CRuntime, CompilerFamily, CompilerId, CxxStdlib};
use boba_cache::{ArtifactManifest, BinaryCache, BuildKey, BuildKeyInput};
use boba_core::{PackageId, SourceId, Version};
use boba_manifest::Manifest;
use boba_planner::{CostModel, JointPlanner, PlanRequest, PlannedUnit};
use boba_registry::LocalRegistry;
use boba_resolver::{
    ExactSolver, PubGrubSolver, Registries, ResolveRequest, ResolveRoot, Solver, VersionPolicy,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct Entry {
    cached: bool,
    cost: u32,
}

struct Model(BTreeMap<String, BTreeMap<Version, Entry>>);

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
        _: &AbiProfile,
        _: bool,
    ) -> Result<Option<BuildKey>, boba_cache::Error> {
        Ok(
            self.0[&input.package.name.to_string()][&input.package.version]
                .cached
                .then(|| BuildKey::compute(input)),
        )
    }
}

struct UnitCost;

impl CostModel for UnitCost {
    fn compile_cost(&self, _: &PlannedUnit) -> u64 {
        1
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let mode = env::args().nth(1).ok_or("expected pubgrub or exact")?;
    let manifest = Manifest::from_path("boba.toml")?;
    let registry = LocalRegistry::open("registry")?;
    let source = registry.source().clone();
    let target = manifest.package.targets.first().ok_or("no target")?.clone();
    let registries: Registries = BTreeMap::from([(source.clone(), Box::new(registry) as _)]);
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
    let started = Instant::now();
    let lock = match mode.as_str() {
        "pubgrub" => {
            let newest = PubGrubSolver.solve(&request, &registries)?;
            let preferences = model
                .0
                .iter()
                .map(|(name, entries)| {
                    let key = PackageId {
                        name: name.parse()?,
                        source: source.clone(),
                        version: Version::new(0, 0, 0),
                    }
                    .key();
                    let versions = entries
                        .iter()
                        .filter(|(_, e)| e.cached)
                        .map(|(v, _)| v.clone())
                        .collect();
                    Ok::<_, boba_core::Error>((key, versions))
                })
                .collect::<Result<_, _>>()?;
            request.policy = VersionPolicy::PreferVersions(preferences);
            let cached = PubGrubSolver.solve(&request, &registries)?;
            if newest == cached {
                newest
            } else {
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
                    cxx_standard: None,
                    build_profile: "release".into(),
                    flags: BTreeMap::new(),
                };
                JointPlanner
                    .choose(
                        [&newest, &cached].map(|lock| PlanRequest {
                            lock,
                            target: target.clone(),
                            abi: abi.clone(),
                            configs: BTreeMap::new(),
                        }),
                        &model,
                        &UnitCost,
                    )?
                    .ok_or("no candidate")?
                    .clone()
            }
        }
        "exact" => ExactSolver {
            miss_cost: &|_, id| {
                let entry = &model.0[&id.name.to_string()][&id.version];
                if entry.cached { 0 } else { entry.cost }
            },
        }
        .solve(&request, &registries)?,
        _ => return Err("expected pubgrub or exact".into()),
    };
    println!("{}", started.elapsed().as_nanos());
    print!("{}", lock.to_string()?);
    Ok(())
}
