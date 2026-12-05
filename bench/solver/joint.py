#!/usr/bin/env python3
"""Compare the two-candidate cache policy against exact version optimization."""

import argparse
from datetime import date, datetime, timezone
from itertools import product
import json
import platform
from pathlib import Path
import random
import statistics
import subprocess
import sys
import tomllib

if __package__ in (None, ""):
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from bench.compare import check
from bench.compare.run import ARCH, PINS, REPO, SYSTEM, TARGETS, Failed, Session, describe
from bench.solver import universe


def variant_cost(variant):
    profiles = variant["cached_abis"]
    if "exact" in profiles:
        return 0, 0
    if variant["c_only"] and "alternate_cxx" in profiles:
        return 0, 1
    return variant["cost"], 0


def objective(model, costs, chosen, variants):
    quality = check.validate(model, chosen)
    scores = [variant_cost(next(entry for entry in costs[name][v] if entry["name"] == variants[name]))
              for name, v in chosen.items()]
    return [sum(score[0] for score in scores), sum(score[1] for score in scores),
            quality["version_distance"]]


def brute_force(model, costs):
    # All synthetic packages are mandatory via the chain, for every assignment.
    names = list(model["packages"])
    best = None
    for versions in product(*(model["packages"][name] for name in names)):
        chosen = dict(zip(names, versions))
        variants = {name: min(costs[name][v], key=variant_cost)["name"]
                    for name, v in chosen.items()}
        try:
            score = objective(model, costs, chosen, variants)
        except ValueError:
            continue
        if best is None or score < best:
            best = score
    return best


def generate_costs(model, seed, size):
    rng = random.Random(f"{seed}:joint-abi:{size}")
    profiles = ("exact", "alternate_cxx", "incompatible_compiler")
    costs = {}
    for name, versions in model["packages"].items():
        c_only = rng.randrange(2) == 0
        costs[name] = {
            version: [{"name": variant, "c_only": c_only, "cost": rng.randint(1, 100),
                       "cached_abis": [abi for abi in profiles if rng.randrange(8) == 0]}
                      for variant in ("default", "tuned")]
            for version in versions
        }
    return costs


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repeat", type=int, default=5)
    parser.add_argument("--scaling", action="store_true", help="include 250, 1000 and 4000 packages")
    parser.add_argument("--lns", action="store_true", help="also run LNS with 1 s and 5 s budgets")
    parser.add_argument("--resolvo", action="store_true", help="run only the newest-first Resolvo baseline")
    parser.add_argument("--exe", type=Path, default=REPO / "target/release/examples" /
                        ("joint_bench.exe" if SYSTEM == "windows" else "joint_bench"))
    parser.add_argument("--scratch", type=Path, default=Path.home() / "dorn-compare-runs")
    parser.add_argument("--results", type=Path, default=REPO / "bench/results/solver")
    args = parser.parse_args()
    if args.repeat < 1:
        parser.error("--repeat must be positive")
    if args.resolvo and args.lns:
        parser.error("--resolvo and --lns are mutually exclusive")
    stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%S%fZ")
    scratch = args.scratch.resolve() / f"joint-{stamp}"
    print(f"Scratch and raw logs: {scratch}", flush=True)
    seed = PINS["baseline"]["seed"]
    entries = []
    timeout = 60
    heading = "Resolvo + JointPlanner" if args.resolvo else "Exact joint optimization"
    lines = [f"# {heading}", "", f"Linux-first benchmark: {platform.platform()}.",
             f"{args.repeat} measured processes per row; median [min, max]. Objective is (miss cost, ABI relaxations, version distance).",
             f"Timeout: {timeout} seconds per process. Timings and RSS summarize completed trials only.",
             "", "| Workload | Solver | Solve + plan (ms) | Wall (s) | Peak RSS (MiB) | Objective | Completed |",
             "|---|---|---|---|---|---|---|"]
    sizes = universe.SIZES | universe.SCALING_SIZES if args.scaling else universe.SIZES
    for size in sizes:
        for bounded in (False, True):
            label = f"{size} / {'bounded' if bounded else 'lower-only'}"
            model = universe.generate(size, seed, bounded)
            costs = generate_costs(model, seed, size)
            optimum = brute_force(model, costs) if size == "small" else None
            work = scratch / f"{size}-{int(bounded)}"
            universe.dorn(work, model, f"{ARCH}-{TARGETS[SYSTEM]}")
            universe.save(work / "universe.json", model)
            universe.save(work / "costs.json", costs)
            if args.resolvo:
                solvers = ("resolvo",)
            else:
                solvers = ("pubgrub", "exact", "lns-1s", "lns-5s") if args.lns else ("pubgrub", "exact")
            for solver in solvers:
                print(f"{label}: {solver}", flush=True)
                session = Session(solver, [str(args.exe.resolve())], work / solver)
                lns = solver.startswith("lns-")
                command = ["lns", solver[4:-1], seed] if lns else [solver]
                samples = []
                timeouts = 0
                reference_plan = None
                for _ in range(args.repeat):
                    try:
                        output, sample = session.call(command, measured=True, cwd=work, timeout=timeout)
                    except Failed as error:
                        if not isinstance(error.__cause__, subprocess.TimeoutExpired):
                            raise
                        timeouts += 1
                        continue
                    timing, _, plan = output.partition("\n")
                    nanos, *extra = map(int, timing.split())
                    if solver == "resolvo":
                        encoding, solve, releases, requirements = extra
                        sample.update(encoding_seconds=encoding / 1e9, solve_seconds=solve / 1e9,
                                      unit="candidate releases / requirements",
                                      variables=releases, constraints=requirements,
                                      first_solution_seconds=solve / 1e9)
                    if reference_plan is None:
                        reference_plan = plan
                    if not lns:
                        assert plan == reference_plan
                    variant_json, _, lock = plan.partition("\n")
                    packages = tomllib.loads(lock)["package"]
                    chosen = {p["name"]: p["version"] for p in packages if p["name"] != universe.ROOT}
                    if len(chosen) != len(packages) - 1:
                        raise ValueError("lock contains duplicate versions or omitted root")
                    variants = json.loads(variant_json)
                    if solver == "pubgrub":
                        variants = {name: "default" for name in chosen}
                    if set(variants) != set(chosen):
                        raise ValueError("build variants do not match locked packages")
                    if lns or solver == "resolvo":
                        for package in packages:
                            deps = model["roots"] if package["name"] == universe.ROOT else model["packages"][package["name"]][package["version"]]
                            expected = {name: chosen[name] for name in deps}
                            actual = {dep["name"]: dep["version"] for dep in package.get("dependency", [])}
                            if actual != expected:
                                raise ValueError(f"incorrect locked dependencies for {package['name']}")
                    samples.append(sample | {"solve_nanoseconds": nanos,
                                             "objective": objective(model, costs, chosen, variants)})
                scores = sorted(s["objective"] for s in samples)
                score = statistics.median_low(scores) if scores else None
                if not lns:
                    assert all(s["objective"] == score for s in samples)
                else:
                    baseline, exact = entries[-2:] if solver == "lns-1s" else entries[-3:-1]
                    for sample in samples:
                        assert sample["objective"] <= baseline["samples"][0]["objective"]
                        if exact["samples"]:
                            optimum_score = exact["samples"][0]["objective"]
                            assert sample["objective"] >= optimum_score
                            sample["gap_to_exact"] = [actual - best for actual, best in zip(sample["objective"], optimum_score)]
                if optimum is not None and solver == "exact" and score is not None:
                    assert score == optimum, (label, score, optimum)
                    print(f"Brute-force optimum agrees: {score}", flush=True)
                wall = describe([s["seconds"] for s in samples])
                solve_ms = describe([s["solve_nanoseconds"] / 1e6 for s in samples])
                rss = describe([s["peak_rss_bytes"] / 2**20 if s["peak_rss_bytes"] is not None else None
                                for s in samples])
                score_text = tuple(score) if score is not None else "—"
                row = f"| {label} | {solver} | {solve_ms} | {wall} | {rss} | {score_text} | {len(samples)}/{args.repeat} |"
                lines.append(row)
                print(row, flush=True)
                entries.append({"workload": label, "solver": solver, "brute_force_optimum": optimum,
                                "samples": samples, "timeouts": timeouts})
    if args.resolvo:
        suite = "joint-resolvo-scaling" if args.scaling else "joint-resolvo"
    elif args.lns:
        suite = "joint-lns-scaling" if args.scaling else "joint-lns"
    else:
        suite = "joint-scaling" if args.scaling else "joint-abi"
    stem = args.results / f"{date.today()}-{SYSTEM}-{ARCH}-{suite}"
    universe.save(stem.with_suffix(".json"), {"platform": platform.platform(), "seed": seed,
                  "repeat": args.repeat, "timeout_seconds": timeout, "entries": entries})
    universe.dump(stem.with_suffix(".md"), "\n".join(lines) + "\n")


if __name__ == "__main__":
    main()
