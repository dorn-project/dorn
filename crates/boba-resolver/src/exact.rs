use boba_abi::AbiProfile;
use microlp::{ComparisonOp, OptimizationDirection, Problem, Variable};

use super::*;

/// Experimental target-local optimizer for feature-free dependency graphs.
/// Variant estimates are independent of the other selected versions.
pub struct ExactSolver<'a> {
    /// Consumer profiles are needed only for targets with ABI-aware variants.
    pub abis: &'a [AbiProfile],
    pub variants: &'a dyn Fn(&Target, &PackageId) -> Vec<BuildVariant>,
}

#[derive(Default)]
pub struct MissRelaxation {
    pub weights: BTreeMap<PackageId, f64>,
    pub estimate: f64,
    pub lower_bound: u64,
}

type BoundObserver<'a> = dyn FnMut(u64, Option<MissRelaxation>) + 'a;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BuildVariant {
    pub options: BTreeMap<String, String>,
    pub compile_cost: u32,
    /// Producer profiles available for this package ID and these exact options.
    pub cached_abis: Vec<AbiProfile>,
}

impl BuildVariant {
    pub fn cached_abi(&self, consumer: &AbiProfile) -> Option<&AbiProfile> {
        let c_only = self.options.get("boba.language").is_some_and(|v| v == "c");
        self.cached_abis
            .iter()
            .find(|abi| *abi == consumer)
            .or_else(|| {
                self.cached_abis
                    .iter()
                    .find(|abi| consumer.compatible_for_language(abi, c_only))
            })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SelectedVariant {
    pub target: Target,
    pub package: PackageId,
    pub options: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default)]
pub struct ModelFeatures {
    pub candidates: usize,
    pub variables: usize,
    pub edges: usize,
    pub binding_edges: usize,
    pub cost_spread: u32,
    pub component_variables: Vec<usize>,
    pub path_transitions: Option<usize>,
}

struct CandidateGraph<'a> {
    roots: Vec<&'a DependencySpec>,
    required: BTreeSet<PackageKey>,
    graph: BTreeMap<PackageKey, Versions>,
    visited: BTreeSet<PackageId>,
    unsupported: BTreeSet<PackageId>,
    missing_registries: BTreeSet<SourceId>,
}

struct PreparedTarget<'a> {
    target: &'a Target,
    graph: CandidateGraph<'a>,
    components: Vec<BTreeSet<PackageKey>>,
}

pub struct PreparedExact<'a> {
    request: &'a ResolveRequest,
    catalog: Catalog<'a>,
    targets: Vec<PreparedTarget<'a>>,
    pub features: ModelFeatures,
}

pub struct ExactSubset {
    pub lock: Lockfile,
    pub frozen: BTreeSet<PackageKey>,
    pub variants: Vec<SelectedVariant>,
}

struct Refinement<'a> {
    prior: &'a Selection,
    improved: bool,
}

struct PathChoice<'a> {
    version: &'a Version,
    score: [u64; 3],
    next: usize,
}

impl Solver for ExactSolver<'_> {
    fn name(&self) -> &'static str {
        "exact-milp"
    }

    fn solve(&self, req: &ResolveRequest, registries: &Registries) -> Result<Lockfile, Error> {
        Ok(self.solve_with_variants(req, registries)?.0)
    }
}

impl ExactSolver<'_> {
    /// Return the chosen options alongside the version lock, without changing its format.
    pub fn solve_with_variants(
        &self,
        req: &ResolveRequest,
        registries: &Registries,
    ) -> Result<(Lockfile, Vec<SelectedVariant>), Error> {
        self.solve_mode(req, registries, false, &BTreeSet::new())
    }

    /// Require packages to be selected without adding a SemVer constraint.
    pub fn solve_requiring(
        &self,
        req: &ResolveRequest,
        registries: &Registries,
        required: &BTreeSet<PackageKey>,
    ) -> Result<(Lockfile, Vec<SelectedVariant>), Error> {
        self.solve_mode(req, registries, false, required)
    }

    /// Solve independent target-local components separately, with the same additive objective.
    pub fn solve_decomposed(
        &self,
        req: &ResolveRequest,
        registries: &Registries,
    ) -> Result<(Lockfile, Vec<SelectedVariant>), Error> {
        self.solve_mode(req, registries, true, &BTreeSet::new())
    }

    /// Measure separable and component LP lower bounds on compile-miss cost.
    pub fn miss_bounds(
        &self,
        req: &ResolveRequest,
        registries: &Registries,
        mut component_bound: impl FnMut(u64, Option<f64>),
    ) -> Result<(), Error> {
        self.visit_relaxation(req, registries, false, &mut |cheap, lp| {
            component_bound(cheap, lp.map(|value| value.estimate));
        })
    }

    pub fn miss_relaxation(
        &self,
        req: &ResolveRequest,
        registries: &Registries,
    ) -> Result<MissRelaxation, Error> {
        let mut result = MissRelaxation::default();
        self.visit_relaxation(req, registries, true, &mut |_, lp| {
            if let Some(value) = lp {
                result.weights.extend(value.weights);
                result.estimate += value.estimate;
                result.lower_bound += value.lower_bound;
            }
        })?;
        Ok(result)
    }

    fn visit_relaxation(
        &self,
        req: &ResolveRequest,
        registries: &Registries,
        certify: bool,
        component_bound: &mut BoundObserver<'_>,
    ) -> Result<(), Error> {
        let catalog = Catalog {
            registries,
            entries: RefCell::default(),
        };
        let targets: BTreeMap<_, _> = req
            .roots
            .iter()
            .flat_map(|root| &root.targets)
            .map(|target| (target.to_string(), target))
            .collect();
        for target in targets.into_values() {
            let roots: Vec<_> = req
                .roots
                .iter()
                .filter(|root| root.targets.contains(target))
                .collect();
            let mut model = CandidateGraph::load(target, &roots, &catalog, &BTreeSet::new())?;
            if !model.unsupported.is_empty() || !model.missing_registries.is_empty() {
                return Err(Error::Request(
                    "bounds require a complete feature-free model",
                ));
            }
            model.reduce_domains(target)?;
            let components = model.components(target);
            for component in model.split(components) {
                self.select(
                    target,
                    component,
                    &mut Vec::new(),
                    Some((certify, component_bound)),
                    None,
                )?;
            }
        }
        Ok(())
    }

    fn solve_mode(
        &self,
        req: &ResolveRequest,
        registries: &Registries,
        decompose: bool,
        required: &BTreeSet<PackageKey>,
    ) -> Result<(Lockfile, Vec<SelectedVariant>), Error> {
        let mut variants = Vec::new();
        let lock = solve(req, registries, |provider| {
            let mut model =
                CandidateGraph::load(provider.target, &provider.roots, provider.catalog, required)?;
            model.reduce_domains(provider.target)?;
            let components =
                if decompose && model.unsupported.is_empty() && model.missing_registries.is_empty()
                {
                    model.components(provider.target)
                } else {
                    Vec::new()
                };
            self.select_components(provider.target, model, components, &mut variants)
                .map(Some)
        })?;
        Ok((lock, variants))
    }

    fn select_components(
        &self,
        target: &Target,
        mut model: CandidateGraph<'_>,
        components: Vec<BTreeSet<PackageKey>>,
        variants: &mut Vec<SelectedVariant>,
    ) -> Result<Selection, Error> {
        if components.len() <= 1 {
            if let Some(path) = model.linear_path(target) {
                return self.select_path(target, &model, &path, variants);
            }
            return self.select(target, model, variants, None, None);
        }
        let mut selected = Selection::new();
        for component in model.split(components) {
            selected.extend(self.select(target, component, variants, None, None)?);
        }
        Ok(selected)
    }

    pub fn solve_prepared(
        &self,
        prepared: PreparedExact<'_>,
    ) -> Result<(Lockfile, Vec<SelectedVariant>), Error> {
        let PreparedExact {
            request,
            catalog,
            targets,
            ..
        } = prepared;
        let mut targets = targets.into_iter();
        let mut variants = Vec::new();
        let lock = solve_catalog(request, &catalog, |provider| {
            let model = targets
                .next()
                .filter(|model| model.target == provider.target)
                .ok_or(Error::Request("prepared exact model omitted target"))?;
            let components = if model.graph.unsupported.is_empty()
                && model.graph.missing_registries.is_empty()
            {
                model.components
            } else {
                Vec::new()
            };
            self.select_components(provider.target, model.graph, components, &mut variants)
                .map(Some)
        })?;
        Ok((lock, variants))
    }

    /// Optimize a statically budgeted subset of independent components over a valid seed.
    pub fn solve_prepared_subset(
        &self,
        prepared: &mut PreparedExact<'_>,
        seed: &Lockfile,
        mut take: impl FnMut(usize, usize) -> bool,
    ) -> Result<Option<ExactSubset>, Error> {
        let [model] = prepared.targets.as_slice() else {
            return Ok(None);
        };
        if model.components.len() < 2 || !model.graph.complete() {
            return Ok(None);
        }
        let mut ranked: Vec<_> = model
            .components
            .iter()
            .enumerate()
            .filter_map(|(index, keys)| {
                // Components that are unreachable from the root need no solve.
                if !keys.iter().any(|key| model.graph.required.contains(key)) {
                    return None;
                }
                let mut releases = 0;
                let mut edges = 0;
                for summary in keys.iter().flat_map(|key| model.graph.graph[key].values()) {
                    if model.graph.visited.contains(&summary.id) {
                        releases += 1;
                        edges +=
                            mandatory_dependencies(&summary.dependencies, model.target).count();
                    }
                }
                Some((releases, edges, index))
            })
            .collect();
        ranked.sort_unstable();
        let chosen: BTreeSet<_> = ranked
            .into_iter()
            .filter_map(|(releases, edges, index)| take(releases, edges).then_some(index))
            .collect();
        self.replace_components(prepared, seed, &chosen, false)
    }

    /// Prove a strict improvement on the components not already solved exactly.
    pub fn refine_prepared(
        &self,
        mut prepared: PreparedExact<'_>,
        incumbent: &Lockfile,
        frozen: &BTreeSet<PackageKey>,
    ) -> Result<Option<ExactSubset>, Error> {
        let [model] = prepared.targets.as_slice() else {
            return Ok(None);
        };
        if !model.graph.complete() {
            return Ok(None);
        }
        let chosen = model
            .components
            .iter()
            .enumerate()
            .filter_map(|(index, keys)| {
                (keys.is_disjoint(frozen) && !keys.is_disjoint(&model.graph.required))
                    .then_some(index)
            })
            .collect();
        self.replace_components(&mut prepared, incumbent, &chosen, true)
    }

    fn replace_components(
        &self,
        prepared: &mut PreparedExact<'_>,
        seed: &Lockfile,
        chosen: &BTreeSet<usize>,
        refine: bool,
    ) -> Result<Option<ExactSubset>, Error> {
        let PreparedExact {
            request,
            catalog,
            targets,
            ..
        } = prepared;
        let [root] = request.roots.as_slice() else {
            return Ok(None);
        };
        if chosen.is_empty() {
            return Ok(None);
        }
        let [model] = targets.as_mut_slice() else {
            return Err(Error::Request("missing exact target"));
        };
        let mut components = Vec::new();
        let mut index = 0;
        model.components.retain(|keys| {
            let take = chosen.contains(&index);
            index += 1;
            if take {
                components.push(keys.clone());
            }
            !take
        });
        let frozen: BTreeSet<_> = components.iter().flatten().cloned().collect();
        let prior: Selection = seed
            .graph_for(model.target)?
            .packages
            .into_iter()
            .filter_map(|package| {
                let key = PackageKey {
                    name: package.name.clone(),
                    source: package.source.clone(),
                };
                (key != root.package.key()).then(|| (key, package.version.clone()))
            })
            .collect();
        let mut chosen_versions = prior
            .iter()
            .filter(|(key, _)| !frozen.contains(*key))
            .map(|(key, version)| (key.clone(), version.clone()))
            .collect::<Selection>();
        let mut refinement = refine.then_some(Refinement {
            prior: &prior,
            improved: false,
        });
        let mut variants = Vec::new();
        for component in model.graph.split(components) {
            chosen_versions.extend(self.select(
                model.target,
                component,
                &mut variants,
                None,
                refinement.as_mut(),
            )?);
        }
        if refinement.is_some_and(|refinement| !refinement.improved) {
            return Ok(None);
        }
        let mut selection = Some(chosen_versions);
        let lock = solve_catalog(request, catalog, |_| Ok(selection.take()))?;
        Ok(Some(ExactSubset {
            lock,
            frozen,
            variants,
        }))
    }

    /// Features of the unsolved, root-reachable components in a complete single-target model.
    pub fn remaining_features(&self, prepared: &PreparedExact<'_>) -> Option<ModelFeatures> {
        let [model] = prepared.targets.as_slice() else {
            return None;
        };
        if !model.graph.complete() {
            return None;
        }
        let components = model
            .components
            .iter()
            .filter(|keys| !keys.is_disjoint(&model.graph.required));
        if prepared.features.component_variables.len() == 1 {
            return (components.count() == 1).then(|| ModelFeatures {
                path_transitions: None,
                ..prepared.features.clone()
            });
        }
        let mut result = ModelFeatures::default();
        let mut lowest = u32::MAX;
        let mut highest = 0;
        for keys in components.clone() {
            result.edges += model
                .graph
                .roots
                .iter()
                .filter(|dep| keys.contains(&dep_key(dep)))
                .count();
            let variables = result.variables;
            self.summarize_releases(
                model.target,
                &model.graph,
                keys.iter().flat_map(|key| model.graph.graph[key].values()),
                &mut result,
                (&mut lowest, &mut highest),
            );
            result
                .component_variables
                .push(result.variables - variables);
        }
        result.binding_edges = model.graph.binding_edges(
            model.target,
            components.flat_map(|keys| keys.iter().flat_map(|key| model.graph.graph[key].values())),
        );
        result.cost_spread = highest.saturating_sub(lowest);
        result.component_variables.sort_unstable();
        (!result.component_variables.is_empty()).then_some(result)
    }

    fn summarize_releases<'a>(
        &self,
        target: &Target,
        model: &CandidateGraph<'_>,
        releases: impl Iterator<Item = &'a PackageSummary>,
        result: &mut ModelFeatures,
        (lowest, highest): (&mut u32, &mut u32),
    ) {
        for summary in releases {
            let variants = (self.variants)(target, &summary.id);
            result.candidates += variants.len();
            if model.visited.contains(&summary.id) {
                result.variables += 1;
                result.edges += mandatory_dependencies(&summary.dependencies, target).count();
                for variant in variants {
                    *lowest = (*lowest).min(variant.compile_cost);
                    *highest = (*highest).max(variant.compile_cost);
                }
            }
        }
    }

    /// Count active edges and release variables after root-domain and variant folding.
    pub fn model_features(
        &self,
        req: &ResolveRequest,
        registries: &Registries,
    ) -> Result<ModelFeatures, Error> {
        Ok(self.prepare(req, registries)?.features)
    }

    pub fn prepare<'a>(
        &self,
        req: &'a ResolveRequest,
        registries: &'a Registries,
    ) -> Result<PreparedExact<'a>, Error> {
        let catalog = Catalog {
            registries,
            entries: RefCell::default(),
        };
        let targets: BTreeMap<_, _> = req
            .roots
            .iter()
            .flat_map(|root| &root.targets)
            .map(|target| (target.to_string(), target))
            .collect();
        let mut result = ModelFeatures::default();
        let mut lowest = u32::MAX;
        let mut highest = 0;
        let mut prepared = Vec::new();
        let profile = std::env::var_os("BOBA_BENCH_PROFILE").is_some();
        for target in targets.into_values() {
            let phase = std::time::Instant::now();
            let roots: Vec<_> = req
                .roots
                .iter()
                .filter(|root| root.targets.contains(target))
                .collect();
            let mut model = CandidateGraph::load(target, &roots, &catalog, &BTreeSet::new())?;
            let load = phase.elapsed();
            model.reduce_domains(target)?;
            let reduce = phase.elapsed() - load;
            result.edges += model.roots.len();
            self.summarize_releases(
                target,
                &model,
                model.graph.values().flat_map(BTreeMap::values),
                &mut result,
                (&mut lowest, &mut highest),
            );
            let components = model.components(target);
            result.binding_edges +=
                model.binding_edges(target, model.graph.values().flat_map(BTreeMap::values));
            result
                .component_variables
                .extend(components.iter().map(|keys| {
                    keys.iter()
                        .map(|key| {
                            model.graph[key]
                                .values()
                                .filter(|summary| model.visited.contains(&summary.id))
                                .count()
                        })
                        .sum::<usize>()
                }));
            if profile {
                eprintln!(
                    "candidate model {:.6}s, reduction {:.6}s, feature summary {:.6}s",
                    load.as_secs_f64(),
                    reduce.as_secs_f64(),
                    (phase.elapsed() - load - reduce).as_secs_f64()
                );
            }
            prepared.push(PreparedTarget {
                target,
                graph: model,
                components,
            });
        }
        result.cost_spread = highest.saturating_sub(lowest);
        result.component_variables.sort_unstable();
        if let [model] = prepared.as_slice() {
            if let Some(path) = model.graph.linear_path(model.target) {
                result.path_transitions = Some(
                    path.windows(2)
                        .map(|pair| pair[0].1.saturating_mul(pair[1].1))
                        .fold(0, usize::saturating_add),
                );
            }
        }
        Ok(PreparedExact {
            request: req,
            catalog,
            targets: prepared,
            features: result,
        })
    }

    fn select_path(
        &self,
        target: &Target,
        model: &CandidateGraph<'_>,
        path: &[(&PackageKey, usize)],
        variants: &mut Vec<SelectedVariant>,
    ) -> Result<Selection, Error> {
        let abi = self.target_abi(target)?;
        let mut options = BTreeMap::new();
        let mut layers = Vec::<Vec<PathChoice<'_>>>::with_capacity(path.len());
        for &(key, size) in path.iter().rev() {
            let mut layer = Vec::with_capacity(size);
            for (rank, (version, summary)) in model.graph[key].iter().rev().enumerate() {
                if !model.visited.contains(&summary.id) {
                    continue;
                }
                let (miss, relaxed, config) = self.release_cost(target, abi, &summary.id)?;
                let (next, suffix) = if let Some(child) = layers.last() {
                    let dep = mandatory_dependencies(&summary.dependencies, target)
                        .next()
                        .ok_or(Error::Request("exact path omitted an edge"))?;
                    let Some((index, best)) = child
                        .iter()
                        .enumerate()
                        .filter(|(_, choice)| dep.req.matches(choice.version))
                        .min_by_key(|(_, choice)| choice.score)
                    else {
                        continue;
                    };
                    (index, best.score)
                } else {
                    (0, [0; 3])
                };
                options.insert(&summary.id, config);
                layer.push(PathChoice {
                    version,
                    score: [
                        miss + suffix[0],
                        relaxed + suffix[1],
                        rank as u64 + suffix[2],
                    ],
                    next,
                });
            }
            layers.push(layer);
        }
        let mut next = layers
            .last()
            .into_iter()
            .flatten()
            .enumerate()
            .min_by_key(|(_, choice)| choice.score)
            .map(|(index, _)| index)
            .ok_or_else(|| Error::Conflict(format!("{target}: no compatible exact path")))?;
        let mut selected = BTreeMap::new();
        for ((key, _), layer) in path.iter().zip(layers.iter().rev()) {
            let choice = &layer[next];
            selected.insert(*key, choice.version);
            next = choice.next;
        }
        collect_selection(
            target,
            &model.graph,
            model.required.clone(),
            options,
            variants,
            |key| selected.get(key).copied(),
        )
    }

    fn target_abi(&self, target: &Target) -> Result<Option<&AbiProfile>, Error> {
        let mut abis = self.abis.iter().filter(|abi| &abi.target == target);
        let abi = abis.next();
        if abis.next().is_some() {
            return Err(Error::Request("exact solver requires one ABI per target"));
        }
        Ok(abi)
    }

    fn release_cost(
        &self,
        target: &Target,
        abi: Option<&AbiProfile>,
        id: &PackageId,
    ) -> Result<(u64, u64, BTreeMap<String, String>), Error> {
        let variants = (self.variants)(target, id);
        if abi.is_none() && variants.iter().any(|v| !v.cached_abis.is_empty()) {
            return Err(Error::Request("exact solver requires an ABI per target"));
        }
        variants
            .into_iter()
            .map(|variant| {
                let (miss, relaxed) = abi
                    .and_then(|abi| {
                        variant
                            .cached_abi(abi)
                            .map(|hit| (0, u64::from(hit != abi)))
                    })
                    .unwrap_or((u64::from(variant.compile_cost), 0));
                (miss, relaxed, variant.options)
            })
            .min()
            .ok_or(Error::Request(
                "exact solver requires at least one build variant per version",
            ))
    }

    fn select(
        &self,
        target: &Target,
        model: CandidateGraph<'_>,
        selected_variants: &mut Vec<SelectedVariant>,
        component_bound: Option<(bool, &mut BoundObserver<'_>)>,
        refinement: Option<&mut Refinement<'_>>,
    ) -> Result<Selection, Error> {
        let CandidateGraph {
            roots,
            required,
            graph,
            visited,
            unsupported,
            missing_registries,
        } = model;
        if required.is_empty() {
            return Ok(Selection::new());
        }
        let mandatory = |dep: &&DependencySpec| !dep.optional;
        let abi = self.target_abi(target)?;
        let distance_weight = 1 + graph
            .values()
            .map(|v| v.len().saturating_sub(1) as u64)
            .sum::<u64>();
        let compile_weight = distance_weight.saturating_mul(1 + graph.len() as u64);
        let mut problem = Problem::new(OptimizationDirection::Minimize);
        let certify = component_bound
            .as_ref()
            .is_some_and(|(certify, _)| *certify);
        let mut rows = Vec::new();
        let mut costs = Vec::new();
        let mut objective = BTreeMap::new();
        let mut variables = BTreeMap::<_, BTreeMap<_, Variable>>::new();
        let mut blocked = Vec::new();
        let mut options = BTreeMap::new();
        let mut package_min = BTreeMap::new();
        let mut bound = 0u64;
        for (key, versions) in &graph {
            let mut choices = BTreeMap::new();
            let mut max = 0;
            for (rank, (version, summary)) in versions.iter().rev().enumerate() {
                if !visited.contains(&summary.id) {
                    continue;
                }
                let issue = if unsupported.contains(&summary.id) {
                    Some(Error::Unimplemented("exact resolution with features"))
                } else if missing_registries.is_empty() {
                    None
                } else {
                    active(&summary.dependencies, target)
                        .filter(mandatory)
                        .find(|dep| missing_registries.contains(&dep.source))
                        .map(|dep| Error::MissingRegistry(dep.source.clone()))
                };
                if let Some(issue) = issue {
                    let var = problem.add_binary_var(0.0);
                    choices.insert(version.clone(), var);
                    blocked.push((key, var, issue));
                    continue;
                }
                // Only versions affect the graph, so a worse variant cannot improve the solution.
                let (miss, relaxed, config) = self.release_cost(target, abi, &summary.id)?;
                options.insert(&summary.id, config);
                let cost = if component_bound.is_some() {
                    package_min
                        .entry(key)
                        .and_modify(|v: &mut u64| *v = (*v).min(miss))
                        .or_insert(miss);
                    choices.insert(version.clone(), problem.add_var(miss as f64, (0.0, 1.0)));
                    if certify {
                        costs.push(miss);
                    }
                    miss
                } else {
                    let cost = miss
                        .saturating_mul(compile_weight)
                        .saturating_add(relaxed.saturating_mul(distance_weight))
                        .saturating_add(rank as u64);
                    let var = problem.add_binary_var(cost as f64);
                    if refinement.is_some() {
                        objective.insert(var, cost);
                    }
                    choices.insert(version.clone(), var);
                    cost
                };
                max = max.max(cost);
            }
            bound = bound.saturating_add(max);
            if !choices.is_empty() {
                add_row(
                    &mut problem,
                    certify.then_some(&mut rows),
                    choices.values().map(|&v| (v, 1.0)),
                    ComparisonOp::Le,
                    1.0,
                );
            }
            variables.insert(key.clone(), choices);
        }
        if bound > (1 << 45) {
            return Err(Error::Request(
                "exact solver objective exceeds numeric range",
            ));
        }
        if component_bound.is_none()
            && refinement.is_none()
            && blocked.is_empty()
            && variables.values().all(|choices| choices.len() <= 1)
        {
            // With no version choices, presolve has already established the required closure.
            return collect_selection(
                target,
                &graph,
                required,
                options,
                selected_variants,
                |key| variables[key].keys().next(),
            );
        }
        let allowed = |dep: &DependencySpec| {
            variables[&dep_key(dep)]
                .iter()
                .filter_map(|(version, &var)| dep.req.matches(version).then_some(var))
                .collect::<BTreeSet<_>>()
        };
        for key in &required {
            if !roots.iter().any(|dep| dep_key(dep) == *key) {
                add_row(
                    &mut problem,
                    certify.then_some(&mut rows),
                    variables[key].values().map(|&var| (var, 1.0)),
                    ComparisonOp::Ge,
                    1.0,
                );
            }
        }
        for dep in &roots {
            add_row(
                &mut problem,
                certify.then_some(&mut rows),
                allowed(dep).into_iter().map(|var| (var, 1.0)),
                ComparisonOp::Ge,
                1.0,
            );
        }
        let mut edges = Vec::new();
        for (key, versions) in &graph {
            let mut requirements = BTreeMap::<_, BTreeMap<_, BTreeSet<_>>>::new();
            for (version, summary) in versions {
                let Some(&parent) = variables[key].get(version) else {
                    continue;
                };
                for dep in active(&summary.dependencies, target).filter(mandatory) {
                    // Unknown registry contents cannot constrain the reachability witness.
                    if missing_registries.contains(&dep.source) {
                        continue;
                    }
                    let allowed = allowed(dep);
                    requirements
                        .entry(dep_key(dep))
                        .or_default()
                        .entry(parent)
                        .and_modify(|prior| prior.retain(|var| allowed.contains(var)))
                        .or_insert(allowed);
                }
            }
            if !blocked.is_empty() {
                for (child, parents) in &requirements {
                    edges.extend(parents.keys().map(|&parent| (key, child.clone(), parent)));
                }
            }
            for parents in requirements.values() {
                for allowed in parents.values().collect::<BTreeSet<_>>() {
                    // Mutually exclusive parent choices can share one bound, tightening the relaxation.
                    let mut terms: BTreeMap<_, _> = allowed.iter().map(|&var| (var, 1.0)).collect();
                    for (&parent, eligible) in parents {
                        if eligible.is_subset(allowed) {
                            *terms.entry(parent).or_default() -= 1.0;
                        }
                    }
                    add_row(
                        &mut problem,
                        certify.then_some(&mut rows),
                        terms.into_iter().filter(|(_, coef)| *coef != 0.0),
                        ComparisonOp::Ge,
                        0.0,
                    );
                }
            }
        }
        if !blocked.is_empty() {
            let reachable = reachable_issue(problem.clone(), required.clone(), edges, &blocked)
                .map_err(|error| Error::Conflict(format!("{target}: {error}")))?;
            if let Some(index) = reachable {
                return Err(blocked.swap_remove(index).2);
            }
            problem.add_constraint(
                blocked.into_iter().map(|(_, var, _)| (var, 1.0)),
                ComparisonOp::Eq,
                0.0,
            );
        }
        if let Some((certify, emit)) = component_bound {
            let mut forced = required.clone();
            let mut pending: Vec<_> = required.into_iter().collect();
            while let Some(key) = pending.pop() {
                let mut releases = graph[&key].values().filter(|s| visited.contains(&s.id));
                let children = |s: &PackageSummary| {
                    mandatory_dependencies(&s.dependencies, target)
                        .map(dep_key)
                        .collect::<BTreeSet<_>>()
                };
                if let Some(first) = releases.next() {
                    let mut common = children(first);
                    for release in releases {
                        common.retain(|child| {
                            mandatory_dependencies(&release.dependencies, target)
                                .any(|dep| dep_key(dep) == *child)
                        });
                    }
                    pending.extend(
                        common
                            .into_iter()
                            .filter(|child| forced.insert(child.clone())),
                    );
                }
            }
            let cheap = forced.iter().filter_map(|key| package_min.get(key)).sum();
            emit(cheap, None);
            let lp = problem
                .solve()
                .map_err(|error| Error::Conflict(format!("{target}: {error}")))?;
            let weights = if certify {
                graph
                    .iter()
                    .flat_map(|(key, releases)| {
                        variables[key]
                            .iter()
                            .map(|(version, &var)| (releases[version].id.clone(), lp[var]))
                    })
                    .collect()
            } else {
                BTreeMap::new()
            };
            let certified = if certify && lp.objective() > cheap as f64 {
                certify_bound(&costs, &rows, &lp)
                    .unwrap_or(cheap)
                    .max(cheap)
            } else {
                cheap
            };
            emit(
                0,
                Some(MissRelaxation {
                    weights,
                    estimate: lp.objective(),
                    lower_bound: certified,
                }),
            );
            return Ok(Selection::new());
        }
        let objective_value = |selection: &Selection| -> Result<u64, Error> {
            selection
                .iter()
                .filter(|(key, _)| graph.contains_key(*key))
                .map(|(key, version)| {
                    variables[key]
                        .get(version)
                        .and_then(|var| objective.get(var))
                        .copied()
                        .ok_or(Error::Request(
                            "exact refinement cannot score the incumbent",
                        ))
                })
                .sum()
        };
        let cutoff_value = refinement
            .as_ref()
            .map(|refinement| objective_value(refinement.prior))
            .transpose()?;
        if let Some(value) = cutoff_value {
            problem.add_constraint(
                objective
                    .iter()
                    .filter(|&(_, &cost)| cost != 0)
                    .map(|(&var, &cost)| (var, cost as f64)),
                ComparisonOp::Le,
                value as f64,
            );
        }
        let solution = problem
            .solve()
            .map_err(|error| Error::Conflict(format!("{target}: {error}")))?;
        let selection = collect_selection(
            target,
            &graph,
            required,
            options,
            selected_variants,
            |key| {
                variables[key]
                    .iter()
                    .find_map(|(version, &var)| (solution[var] > 0.5).then_some(version))
            },
        )?;
        if let (Some(refinement), Some(prior)) = (refinement, cutoff_value) {
            let candidate = objective_value(&selection)?;
            if candidate > prior {
                return Err(Error::Request("exact refinement increased the objective"));
            }
            refinement.improved |= candidate < prior;
        }
        Ok(selection)
    }
}

fn collect_selection<'a>(
    target: &Target,
    graph: &BTreeMap<PackageKey, Versions>,
    required: BTreeSet<PackageKey>,
    mut options: BTreeMap<&PackageId, BTreeMap<String, String>>,
    selected_variants: &mut Vec<SelectedVariant>,
    selected_version: impl Fn(&PackageKey) -> Option<&'a Version>,
) -> Result<Selection, Error> {
    // Zero-cost, newest versions may be selected even if not needed. Keep only the root closure.
    let mut selected = Selection::new();
    let mut pending: Vec<_> = required.into_iter().collect();
    while let Some(key) = pending.pop() {
        let version = selected_version(&key)
            .ok_or(Error::Request("exact solver omitted an active dependency"))?;
        if selected.insert(key.clone(), version.clone()).is_none() {
            let summary = &graph[&key][version];
            let options = options
                .remove(&summary.id)
                .ok_or(Error::Request("exact solver omitted build options"))?;
            selected_variants.push(SelectedVariant {
                target: target.clone(),
                package: summary.id.clone(),
                options,
            });
            pending.extend(mandatory_dependencies(&summary.dependencies, target).map(dep_key));
        }
    }
    Ok(selected)
}

type Row = (Vec<(Variable, f64)>, ComparisonOp, f64);

fn add_row(
    problem: &mut Problem,
    rows: Option<&mut Vec<Row>>,
    terms: impl Iterator<Item = (Variable, f64)>,
    op: ComparisonOp,
    rhs: f64,
) {
    if let Some(rows) = rows {
        let terms: Vec<_> = terms.collect();
        problem.add_constraint(terms.iter().copied(), op, rhs);
        rows.push((terms, op, rhs));
    } else {
        problem.add_constraint(terms, op, rhs);
    }
}

fn certify_bound(costs: &[u64], rows: &[Row], primal: &microlp::Solution) -> Option<u64> {
    let mut dual = Problem::new(OptimizationDirection::Maximize);
    let mut columns = vec![Vec::new(); costs.len()];
    let mut objective = Vec::new();
    for (terms, op, rhs) in rows {
        let value: f64 = terms.iter().map(|&(var, coef)| primal[var] * coef).sum();
        if (value - rhs).abs() > 1e-6 {
            continue;
        }
        let sign = match op {
            ComparisonOp::Ge => 1.0,
            ComparisonOp::Le => -1.0,
            ComparisonOp::Eq => return None,
        };
        let price = dual.add_var(sign * rhs, (0.0, f64::INFINITY));
        objective.push((price, (sign * rhs) as i128));
        for &(var, coefficient) in terms {
            columns[var.idx()].push((price, sign * coefficient));
        }
    }
    for (column, &cost) in columns.iter().zip(costs) {
        if !column.is_empty() {
            dual.add_constraint(column.iter().copied(), ComparisonOp::Le, cost as f64);
        }
    }
    let solution = dual.solve().ok()?;
    const SCALE: i128 = 1 << 24;
    let price = |var: Variable| {
        let value = (solution[var].max(0.0) * SCALE as f64).round();
        (value.is_finite() && value <= i64::MAX as f64).then_some(value as i128)
    };
    let mut bound = 0i128;
    for (var, coef) in objective {
        bound += coef * price(var)?;
    }
    // Minimize each reduced cost independently over x in [0, 1], using exact arithmetic.
    for (column, &cost) in columns.iter().zip(costs) {
        let mut reduced = i128::from(cost) * SCALE;
        for &(var, coef) in column {
            reduced -= coef as i128 * price(var)?;
        }
        bound += reduced.min(0);
    }
    u64::try_from((bound + SCALE - 1).div_euclid(SCALE).max(0)).ok()
}

#[cfg(test)]
#[test]
fn fractional_lp_certificate_rounds_up_for_integer_miss_cost() {
    let mut problem = Problem::new(OptimizationDirection::Minimize);
    let vars = [(); 3].map(|()| problem.add_var(1.0, (0.0, 1.0)));
    let mut rows = Vec::new();
    for (a, b) in [(0, 1), (1, 2), (0, 2)] {
        add_row(
            &mut problem,
            Some(&mut rows),
            [(vars[a], 1.0), (vars[b], 1.0)].into_iter(),
            ComparisonOp::Ge,
            1.0,
        );
    }
    let primal = problem.solve().unwrap();
    assert_eq!(primal.objective(), 1.5);
    assert_eq!(certify_bound(&[1; 3], &rows, &primal), Some(2));
}

fn mandatory_dependencies<'a>(
    deps: &'a [DependencySpec],
    target: &'a Target,
) -> impl Iterator<Item = &'a DependencySpec> {
    active(deps, target).filter(|dep| !dep.optional)
}

fn reduce_required_domains(
    target: &Target,
    required: &BTreeSet<PackageKey>,
    graph: &BTreeMap<PackageKey, Versions>,
    visited: &mut BTreeSet<PackageId>,
) -> Result<(), Error> {
    if required.is_empty() {
        return Ok(());
    }
    let indices: std::collections::HashMap<_, _> = graph
        .keys()
        .enumerate()
        .map(|(i, key)| ((&key.source, &key.name), i))
        .collect();
    let releases: Vec<Vec<_>> = graph
        .values()
        .map(|versions| {
            versions
                .values()
                .filter(|s| visited.contains(&s.id))
                .collect()
        })
        .collect();
    let mut domains: Vec<_> = releases.iter().map(|v| vec![true; v.len()]).collect();
    let mut incoming = vec![Vec::new(); releases.len()];
    let mut outgoing = Vec::with_capacity(releases.len());
    for (parent, versions) in releases.iter().enumerate() {
        let mut children = BTreeMap::<_, Vec<_>>::new();
        for (release, summary) in versions.iter().enumerate() {
            let mut requirements = BTreeMap::<_, Vec<_>>::new();
            for dep in mandatory_dependencies(&summary.dependencies, target) {
                let child = indices[&(&dep.source, &dep.name)];
                requirements.entry(child).or_default().push(&dep.req);
            }
            for (child, reqs) in requirements {
                let supported: Vec<_> = releases[child]
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| reqs.iter().all(|req| req.matches(&s.id.version)))
                    .map(|(i, _)| i)
                    .collect();
                children
                    .entry(child)
                    .or_default()
                    .push((release, supported));
            }
        }
        for &child in children.keys() {
            incoming[child].push(parent);
        }
        outgoing.push(children);
    }

    let mut required_nodes = vec![false; releases.len()];
    let mut pending = std::collections::VecDeque::new();
    for key in required {
        let node = indices[&(&key.source, &key.name)];
        required_nodes[node] = true;
        pending.push_back(node);
    }
    let mut queued = required_nodes.clone();
    let mut supported = Vec::new();
    let mut changed = Vec::new();
    while let Some(parent) = pending.pop_front() {
        queued[parent] = false;
        let mut count = domains[parent].iter().filter(|&&live| live).count();
        for (&child, constraints) in &outgoing[parent] {
            for (release, eligible) in constraints {
                if domains[parent][*release] && !eligible.iter().any(|&i| domains[child][i]) {
                    domains[parent][*release] = false;
                    count -= 1;
                    changed.push(parent);
                }
            }
            if constraints
                .iter()
                .filter(|(i, _)| domains[parent][*i])
                .count()
                != count
                || count == 0
            {
                continue;
            }
            if !required_nodes[child] {
                required_nodes[child] = true;
                changed.push(child);
            }
            supported.clear();
            supported.resize(domains[child].len(), false);
            for (release, eligible) in constraints {
                if domains[parent][*release] {
                    for &i in eligible {
                        supported[i] = true;
                    }
                }
            }
            for (live, &supported) in domains[child].iter_mut().zip(&supported) {
                if *live && !supported {
                    *live = false;
                    changed.push(child);
                }
            }
            if child == parent {
                count = domains[parent].iter().filter(|&&live| live).count();
            }
        }
        if count == 0 {
            let key = graph
                .keys()
                .nth(parent)
                .ok_or(Error::Request("unknown domain"))?;
            return Err(Error::Conflict(format!(
                "{target}: no version of {}",
                key.name
            )));
        }
        for node in changed.drain(..) {
            for next in std::iter::once(&node).chain(&incoming[node]).copied() {
                if required_nodes[next] && !queued[next] {
                    queued[next] = true;
                    pending.push_back(next);
                }
            }
        }
    }
    for (releases, domain) in releases.into_iter().zip(domains) {
        for (summary, live) in releases.into_iter().zip(domain) {
            if !live {
                visited.remove(&summary.id);
            }
        }
    }
    Ok(())
}

impl<'a> CandidateGraph<'a> {
    fn linear_path(&self, target: &Target) -> Option<Vec<(&PackageKey, usize)>> {
        // shortcut: one mandatory chain with no extra roots or branches; use separator DP for wider graphs.
        let [root] = self.roots.as_slice() else {
            return None;
        };
        if self.required.len() != 1 || !self.complete() || self.graph.len() < 2 {
            return None;
        }
        let mut key = dep_key(root);
        let mut path = Vec::new();
        loop {
            if path.len() == self.graph.len() {
                return None;
            }
            let (stored_key, releases) = self.graph.get_key_value(&key)?;
            let mut live = releases
                .values()
                .filter(|summary| self.visited.contains(&summary.id));
            let first = live.next()?;
            let mut deps = mandatory_dependencies(&first.dependencies, target);
            let child = deps.next();
            if deps.next().is_some() {
                return None;
            }
            let mut size = 1;
            for release in live {
                let mut deps = mandatory_dependencies(&release.dependencies, target);
                match (child, deps.next()) {
                    (None, None) => {}
                    (Some(a), Some(b)) if a.name == b.name && a.source == b.source => {}
                    _ => return None,
                }
                if deps.next().is_some() {
                    return None;
                }
                size += 1;
            }
            path.push((stored_key, size));
            let Some(child) = child else {
                break;
            };
            key = dep_key(child);
        }
        (path.len() == self.graph.len()).then_some(path)
    }

    fn binding_edges<'b>(
        &self,
        target: &Target,
        releases: impl Iterator<Item = &'b PackageSummary>,
    ) -> usize {
        let domains: BTreeMap<_, Vec<_>> = self
            .graph
            .iter()
            .map(|(key, versions)| {
                let live = versions
                    .values()
                    .filter(|summary| self.visited.contains(&summary.id))
                    .map(|summary| &summary.id.version)
                    .collect();
                (key, live)
            })
            .collect();
        releases
            .filter(|summary| self.visited.contains(&summary.id))
            .flat_map(|summary| mandatory_dependencies(&summary.dependencies, target))
            .filter(|dep| {
                domains.get(&dep_key(dep)).is_some_and(|versions| {
                    versions.len() > 1 && versions.iter().any(|version| !dep.req.matches(version))
                })
            })
            .count()
    }

    fn complete(&self) -> bool {
        self.unsupported.is_empty() && self.missing_registries.is_empty()
    }
    fn reduce_domains(&mut self, target: &Target) -> Result<(), Error> {
        if self.complete() {
            reduce_required_domains(target, &self.required, &self.graph, &mut self.visited)?;
        }
        Ok(())
    }

    fn load(
        target: &'a Target,
        roots: &[&'a ResolveRoot],
        catalog: &Catalog<'_>,
        required: &BTreeSet<PackageKey>,
    ) -> Result<Self, Error> {
        let roots: Vec<_> = roots
            .iter()
            .flat_map(|root| active(&root.dependencies, target).filter(|dep| !dep.optional))
            .collect();
        if roots.iter().any(|dep| !dep.features.is_empty()) {
            return Err(Error::Unimplemented("exact resolution with features"));
        }
        let mut root_reqs = BTreeMap::<_, Vec<_>>::new();
        for dep in &roots {
            root_reqs.entry(dep_key(dep)).or_default().push(&dep.req);
        }
        let mut pending: Vec<_> = required.iter().cloned().map(|key| (key, None)).collect();
        pending.extend(
            roots
                .iter()
                .map(|dep| (dep_key(dep), Some(dep.req.clone()))),
        );
        let mut graph = BTreeMap::new();
        let mut visited = BTreeSet::new();
        let mut unsupported = BTreeSet::new();
        let mut missing_registries = BTreeSet::new();
        let mut seen_requirements = std::collections::HashSet::new();
        while let Some((key, req)) = pending.pop() {
            if missing_registries.contains(&key.source)
                || !seen_requirements.insert((key.clone(), req.clone()))
            {
                continue;
            }
            if let std::collections::btree_map::Entry::Vacant(entry) = graph.entry(key.clone()) {
                match catalog.with_versions(&key, Clone::clone) {
                    Ok(versions) => entry.insert(versions),
                    Err(Error::MissingRegistry(source))
                        if !roots.iter().any(|dep| dep.source == source)
                            && !required.iter().any(|key| key.source == source) =>
                    {
                        missing_registries.insert(source);
                        continue;
                    }
                    Err(error) => return Err(error),
                };
            }
            for (version, summary) in &graph[&key] {
                if req.as_ref().is_some_and(|req| !req.matches(version))
                    || root_reqs
                        .get(&key)
                        .is_some_and(|reqs| reqs.iter().any(|req| !req.matches(version)))
                    || !visited.insert(summary.id.clone())
                {
                    continue;
                }
                if !summary.features.is_empty() {
                    unsupported.insert(summary.id.clone());
                }
                for child in mandatory_dependencies(&summary.dependencies, target) {
                    if !child.features.is_empty() {
                        unsupported.insert(summary.id.clone());
                    }
                    pending.push((dep_key(child), Some(child.req.clone())));
                }
            }
        }
        Ok(Self {
            required: roots
                .iter()
                .map(|dep| dep_key(dep))
                .chain(required.iter().cloned())
                .collect(),
            roots,
            graph,
            visited,
            unsupported,
            missing_registries,
        })
    }

    fn components(&self, target: &Target) -> Vec<BTreeSet<PackageKey>> {
        let mut adjacent: BTreeMap<_, BTreeSet<_>> = self
            .graph
            .keys()
            .map(|key| (key.clone(), BTreeSet::new()))
            .collect();
        for (key, versions) in &self.graph {
            for summary in versions.values().filter(|s| self.visited.contains(&s.id)) {
                for dep in mandatory_dependencies(&summary.dependencies, target) {
                    let child = dep_key(dep);
                    if self.graph.contains_key(&child) {
                        adjacent
                            .entry(key.clone())
                            .or_default()
                            .insert(child.clone());
                        adjacent.entry(child).or_default().insert(key.clone());
                    }
                }
            }
        }
        let mut components = Vec::new();
        while let Some((key, neighbors)) = adjacent.pop_first() {
            let mut component = BTreeSet::from([key]);
            let mut pending: Vec<_> = neighbors.into_iter().collect();
            while let Some(key) = pending.pop() {
                if let Some(neighbors) = adjacent.remove(&key) {
                    pending.extend(neighbors);
                    component.insert(key);
                }
            }
            components.push(component);
        }
        components
    }

    fn split(&mut self, components: Vec<BTreeSet<PackageKey>>) -> Vec<Self> {
        let mut roots_by_package = BTreeMap::<_, Vec<_>>::new();
        for &dep in &self.roots {
            roots_by_package.entry(dep_key(dep)).or_default().push(dep);
        }
        components
            .into_iter()
            .map(|keys| {
                let mut graph = BTreeMap::new();
                let mut visited = BTreeSet::new();
                for key in &keys {
                    if let Some(versions) = self.graph.remove(key) {
                        visited.extend(
                            versions
                                .values()
                                .filter(|summary| self.visited.remove(&summary.id))
                                .map(|summary| summary.id.clone()),
                        );
                        graph.insert(key.clone(), versions);
                    }
                }
                let roots = keys
                    .iter()
                    .filter_map(|key| roots_by_package.remove(key))
                    .flatten()
                    .collect();
                Self {
                    roots,
                    required: self.required.intersection(&keys).cloned().collect(),
                    graph,
                    visited,
                    unsupported: BTreeSet::new(),
                    missing_registries: BTreeSet::new(),
                }
            })
            .collect()
    }
}

fn reachable_issue(
    mut problem: Problem,
    roots: BTreeSet<PackageKey>,
    edges: Vec<(&PackageKey, PackageKey, Variable)>,
    blocked: &[(&PackageKey, Variable, Error)],
) -> Result<Option<usize>, microlp::Error> {
    // A unit of flow witnesses a path from a root to a selected release with a deferred error.
    let mut balances = BTreeMap::<PackageKey, BTreeMap<Variable, f64>>::new();
    let arc = |problem: &mut Problem, selected| {
        let flow = problem.add_var(0.0, (0.0, 1.0));
        problem.add_constraint([(flow, 1.0), (selected, -1.0)], ComparisonOp::Le, 0.0);
        flow
    };
    for key in roots {
        let supply = problem.add_var(0.0, (0.0, 1.0));
        balances.entry(key).or_default().insert(supply, 1.0);
    }
    for (parent, child, selected) in edges {
        if parent != &child {
            let flow = arc(&mut problem, selected);
            balances
                .entry(parent.clone())
                .or_default()
                .insert(flow, -1.0);
            balances.entry(child).or_default().insert(flow, 1.0);
        }
    }
    let sinks = blocked
        .iter()
        .map(|(key, selected, _)| {
            let flow = arc(&mut problem, *selected);
            balances
                .entry((*key).clone())
                .or_default()
                .insert(flow, -1.0);
            (flow, 1.0)
        })
        .collect::<Vec<_>>();
    problem.add_constraint(sinks.iter().copied(), ComparisonOp::Eq, 1.0);
    for balance in balances.into_values() {
        problem.add_constraint(balance, ComparisonOp::Eq, 0.0);
    }
    match problem.solve() {
        Ok(solution) => {
            Ok((0..sinks.len())
                .max_by(|&a, &b| solution[sinks[a].0].total_cmp(&solution[sinks[b].0])))
        }
        Err(microlp::Error::Infeasible) => Ok(None),
        Err(error) => Err(error),
    }
}
