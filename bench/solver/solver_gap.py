#!/usr/bin/env python3
"""Measure the same joint model under equal Linux process-wall budgets."""

import argparse
import json
from pathlib import Path
import platform
from statistics import median, median_low
import sys
import tomllib

if __package__ in (None, ""):
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from bench.solver.exact_adapters import Problem
from bench.solver.joint import generate_costs, objective
from bench.solver.real_universe import checksum, extract
from bench.compare.run import ARCH, PINS, REPO, TARGETS
from bench.solver.solver_baselines import measure, measure_process
from bench.solver import universe

SOLVERS = ("pubgrub", "resolvo", "exact", "hybrid", "auto", "clingo", "rc2")
EXPERIMENTAL = ("core", "lp", "guided", "auto-guided")
BUDGETS = (1, 5, 30)


def score(model, costs, variants, lock, default):
    packages = tomllib.loads(lock)["package"]
    chosen = {p["name"]: p["version"] for p in packages if p["name"] != universe.ROOT}
    if set(chosen) != model["packages"].keys() or len(chosen) != len(packages) - 1:
        raise ValueError("expected all mandatory packages plus one root")
    for pkg in packages:
        name = pkg["name"]
        deps = model["roots"] if name == universe.ROOT else model["packages"][name][pkg["version"]]
        actual = {dep["name"]: dep["version"] for dep in pkg.get("dependency", [])}
        if actual != {dep: chosen[dep] for dep in deps}:
            raise ValueError(f"{name}: incorrect locked edges")
    if default and not variants:
        variants = {name: "default" for name in chosen}
    if variants.keys() != chosen.keys():
        raise ValueError("build variants do not match the lock")
    return objective(model, costs, chosen, variants)


def rust_trial(exe, work, output, model, costs, solver, budget):
    argv = [str(exe), solver]
    finish_baseline = solver in ("hybrid", "guided", "auto", "auto-guided", "core", "warm", "lp")
    if finish_baseline:
        argv.append(str(budget))
    code, wall, rss = measure_process(argv, output, budget, cwd=work,
                                      finish_baseline=finish_baseline)
    row = dict(status="timeout" if code == 137 else "error" if code else "feasible",
               wall_seconds=wall, peak_rss_bytes=rss, proven_optimal=False)
    lines = (output / "events").read_text().splitlines(keepends=True)
    fallback = None
    incumbent = None
    exact_proof = False
    while lines and lines[0].startswith(("fallback ", "decision ", "fallback-reason ", "lp-bound ",
                                         "incumbent ", "proof ")):
        line = lines.pop(0)
        if not line.endswith("\n"):
            break
        event, data = line.split(" ", 1)
        if event == "fallback":
            fallback = json.loads(data)
        elif event == "incumbent":
            incumbent = json.loads(data)
        elif event == "proof":
            exact_proof = data.strip() == "exact"
        elif event == "decision":
            row["decision"], row["reason"] = data.strip().split(" ", 1)
        elif event == "lp-bound":
            estimate, bound = data.split()
            row["lp_estimate"], row["certified_miss_bound"] = float(estimate), int(bound)
        else:
            row["fallback_reason"] = json.loads(data)
    if code and code != 137:
        row["error"] = (output / "errors").read_text().strip()
    elif code == 0 and wall <= budget and lines:
        timing, variants, *lock = lines
        row["solver_seconds"] = int(timing.split()[0]) / 1e9
        row["objective"] = score(model, costs, json.loads(variants), "".join(lock),
                                 solver == "pubgrub" or "fallback_reason" in row)
        if "fallback_reason" in row:
            row["status"] = "fallback"
        elif solver == "exact" or row.get("decision") == "exact" or exact_proof:
            row.update(status="optimal", proven_optimal=True)
        elif solver == "lp" and row["objective"][0] == row.get("certified_miss_bound"):
            row.update(status="miss-optimal", proven_miss_optimal=True)
    elif incumbent is not None:
        variants, lock = incumbent
        row.update(status="feasible", objective=score(model, costs, variants, lock, False),
                   refinement_reason="external safety deadline")
    elif fallback is not None:
        row.update(status="fallback", objective=score(model, costs, {}, fallback, True))
        row.setdefault("fallback_reason", "external safety deadline")
    elif code == 0:
        row["status"] = "timeout"
    return row


def reference(problem, rows):
    proven = {tuple(s["objective"]) for s in rows if s["proven_optimal"]}
    feasible = [tuple(s["objective"]) for s in rows if "objective" in s]
    if len(proven) > 1 or (proven and min(feasible) < min(proven)):
        raise ValueError(f"inconsistent optimum {proven}; best feasible {min(feasible)}")
    optimum = next(iter(proven), None)
    # Dropping all dependency constraints yields a valid lower bound.
    relaxed = [min(problem.coeffs[v] for v in group) for group in problem.groups]
    bounds = [tuple(sum(coeff[i] for coeff in relaxed) for i in range(3))]
    for row in rows:
        if "certified_miss_bound" in row:
            bounds.append((row["certified_miss_bound"], 0, 0))
        bound = row.get("best_bound")
        if bound and bound["unit"] == "weighted":
            cost, tail = divmod(bound["value"], problem.cost_base)
            relax, distance = divmod(tail, problem.distance_base)
            bounds.append((cost, relax, distance))
        elif bound and bound["unit"] == "lexicographic" and len(bound["value"]) == 3:
            bounds.append(tuple(bound["value"]))
    best = max(bounds)
    if feasible and best > min(feasible):
        raise ValueError(f"reported bound {best} exceeds feasible solution {min(feasible)}")
    if optimum is not None:
        return "proven optimum", optimum
    return "lower bound", best


def report(data):
    lines = [
        "# Equal-budget joint solver gaps", "",
        f"Linux: {data['platform']}; seed {data['seed']}; {data['repeat']} serial repeats.",
        "All solvers have the same outer process wall deadline including startup and input loading.",
        "Wall time includes teardown; objectives and signed gaps are lexicographic (miss cost, ABI relaxations, version distance).",
        "Reference is the best proven optimum across all budgets, or the strongest available lower bound; "
        "a gap to a lower bound is not an observed optimality gap.",
        "Hybrid/auto use the production work cap, safety fallback, and auto estimator with synthetic variant/cache inputs. "
        "The process budget charges preparation of the fallback as well as optimization. "
        "Hybrid and auto fall back to a validated Resolvo seed when available, otherwise to the "
        "benchmark PubGrub + JointPlanner candidate. "
        "Fixtures and cache costs are not real installations.", "",
        "## Workloads", "",
        "| Graph | Packages | Releases | Release edges | Fixture SHA-256 | Reference |",
        "|---|---:|---:|---:|---|---|",
    ]
    for graph in data["graphs"]:
        ref = graph["reference"]
        lines.append(f"| {graph['name']} | {graph['packages']} | {graph['releases']} | "
                     f"{graph['edges']} | `{graph['sha256']}` | {ref['kind']} {tuple(ref['objective'])} |")
    for graph in data["graphs"]:
        if metadata := graph.get("provenance"):
            lines.extend(["", f"- **{graph['name']}:** commit `{metadata['commit']}`, "
                          f"{metadata['input_files']} inputs, input hash `{metadata['input_sha256']}`, "
                          f"extraction hash `{metadata['extraction_sha256']}`. "
                          f"Omissions: {json.dumps(metadata['omissions'], sort_keys=True)}."])
    lines.extend(["", "## Hybrid gaps and auto decisions", "",
                  "Auto is counted worse only if either explicit optimizer returned a strictly better median "
                  "incumbent at the same budget. A tied objective, including fallback ties, is not a quality miss.", "",
                  "| Graph | Budget s | Hybrid gap | Hybrid fallback / attempts | Auto choice | Better explicit mode |",
                  "|---|---:|---|---:|---|---|"])
    details = []
    for graph in data["graphs"]:
        ref = graph["reference"]["objective"]
        for block in graph["budgets"]:
            rows = block["solvers"]
            scores = {mode: median_low([tuple(s["objective"]) for s in samples if "objective" in s])
                      for mode, samples in rows.items() if any("objective" in s for s in samples)}
            better = min((m for m in ("exact", "hybrid") if m in scores),
                         key=scores.get, default=None)
            if better and "auto" in scores and scores["auto"] <= scores[better]:
                better = None
            decisions = ", ".join(sorted({s.get("decision", "unavailable") for s in rows.get("auto", [])}))

            def gap(mode):
                return tuple(a - b for a, b in zip(scores[mode], ref)) if mode in scores else "—"

            hybrid = rows.get("hybrid", [])
            fallbacks = sum(s["status"] == "fallback" for s in hybrid)
            lines.append(f"| {graph['name']} | {block['seconds']} | {gap('hybrid')} | "
                         f"{fallbacks}/{len(hybrid)} | {decisions or '—'} | {better or '—'} |")
            for mode, samples in rows.items():
                wall = median(s["wall_seconds"] for s in samples)
                rss = median(s["peak_rss_bytes"] for s in samples) / 2**20
                statuses = ", ".join(f"{status}:{sum(s['status'] == status for s in samples)}"
                                     for status in sorted({s["status"] for s in samples}))
                details.append(f"| {graph['name']} | {block['seconds']} | {mode} | {wall:.3f} | {rss:.2f} | "
                               f"{scores.get(mode, '—')} | {gap(mode)} | {statuses} |")
    lines.extend(["", "## Complete results", "", "Wall/RSS are medians of all attempts. "
                  "Objectives are median-low among valid incumbents; missing incumbents are shown as dashes.", "",
                  "| Graph | Budget s | Solver | Wall s | RSS MiB | Objective | Gap | Trial status |",
                  "|---|---:|---|---:|---:|---|---|---|", *details])
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scratch", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--exe", type=Path, default=REPO / "target/release/examples/joint_bench")
    parser.add_argument("--tools", type=Path, default=Path.home() / "dorn-compare-tools")
    parser.add_argument("--sizes", type=int, nargs="+", default=[250, 4000])
    parser.add_argument("--real-limit", type=int, default=1000)
    parser.add_argument("--repeat", type=int, default=3)
    parser.add_argument("--family", nargs="+", choices=(*universe.FAMILIES, "vcpkg", "spack"),
                        default=[*universe.FAMILIES, "vcpkg", "spack"])
    parser.add_argument("--cell", action="append", default=[], help="rerun GRAPH:SECONDS (repeatable)")
    parser.add_argument("--solver", nargs="+", choices=(*SOLVERS, *EXPERIMENTAL), default=SOLVERS)
    args = parser.parse_args()
    if not sys.platform.startswith("linux") or args.repeat < 1 or args.real_limit < 1:
        parser.error("requires Linux, a positive real-world limit and at least one repeat")
    scratch = args.scratch.resolve()
    scratch.mkdir(parents=True, exist_ok=False)
    seed = PINS["baseline"]["seed"]
    cells = {(f"{family}-{size}", budget) for family in args.family
             for size in (args.sizes if family in universe.FAMILIES else [args.real_limit])
             for budget in BUDGETS}
    if args.cell:
        requested = {tuple(cell.rsplit(":", 1)) for cell in args.cell}
        cells = {(name, budget) for name, budget in cells if (name, str(budget)) in requested}
        if len(cells) != len(requested):
            parser.error("unknown graph or budget in --cell")
    data = dict(platform=platform.platform(), seed=seed, repeat=args.repeat, graphs=[])
    for family in args.family:
        for size in args.sizes if family in universe.FAMILIES else [args.real_limit]:
            name = f"{family}-{size}"
            budgets = [budget for budget in BUDGETS if (name, budget) in cells]
            if not budgets:
                continue
            model = (universe.structured(family, size, seed) if family in universe.FAMILIES else
                     extract(args.tools.resolve() / family, family, size))
            costs = generate_costs(model, seed, name)
            problem = Problem(model, costs)
            work = scratch / name
            universe.dorn(work, model, f"{ARCH}-{TARGETS['linux']}")
            universe.save(work / "universe.json", model)
            universe.save(work / "costs.json", costs)
            graph = dict(name=name, packages=len(model["packages"]), releases=len(problem.coeffs) - 1,
                         edges=sum(len(deps) for pkg in model["packages"].values() for deps in pkg.values()),
                         sha256=checksum([model, costs]), budgets=[])
            if "provenance" in model:
                graph["provenance"] = model["provenance"]
            for budget in budgets:
                rows = {solver: [] for solver in args.solver}
                for repeat in range(args.repeat):
                    # Rotate order to spread warm-cache and elapsed-time effects.
                    offset = repeat % len(args.solver)
                    for solver in args.solver[offset:] + args.solver[:offset]:
                        output = work / f"{budget}-{repeat}-{solver}"
                        sample = (measure(work, solver, output, budget) if solver in ("clingo", "rc2") else
                                  rust_trial(args.exe.resolve(), work, output, model, costs, solver, budget))
                        rows[solver].append(sample)
                        print(name, budget, repeat + 1, solver, sample["status"], sample.get("objective"), flush=True)
                graph["budgets"].append(dict(seconds=budget, solvers=rows))
            kind, value = reference(problem, [s for b in graph["budgets"] for samples in b["solvers"].values()
                                              for s in samples])
            graph["reference"] = dict(kind=kind, objective=value)
            data["graphs"].append(graph)
            universe.save(args.output.with_suffix(".json"), data)
            universe.dump(args.output.with_suffix(".md"), report(data))


if __name__ == "__main__":
    main()
