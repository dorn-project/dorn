#!/usr/bin/env python3
"""Compare the two-candidate cache policy against exact version optimization."""

import argparse
from datetime import date, datetime, timezone
from itertools import product
import platform
from pathlib import Path
import random
import tomllib

import check
from run import ARCH, HERE, PINS, REPO, SYSTEM, TARGETS, Session, describe
import universe


def objective(model, costs, chosen):
    quality = check.validate(model, chosen)
    return [sum(costs[name][v]["cost"] for name, v in chosen.items()
                if not costs[name][v]["cached"]), quality["version_distance"]]


def brute_force(model, costs):
    # All synthetic packages are mandatory via the chain, for every assignment.
    names = list(model["packages"])
    best = None
    for versions in product(*(model["packages"][name] for name in names)):
        try:
            score = objective(model, costs, dict(zip(names, versions)))
        except ValueError:
            continue
        if best is None or score < best:
            best = score
    return best


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repeat", type=int, default=5)
    parser.add_argument("--exe", type=Path, default=REPO / "target/release/examples" /
                        ("joint_bench.exe" if SYSTEM == "windows" else "joint_bench"))
    parser.add_argument("--scratch", type=Path, default=Path.home() / "boba-compare-runs")
    parser.add_argument("--results", type=Path, default=HERE / "results")
    args = parser.parse_args()
    if args.repeat < 1:
        parser.error("--repeat must be positive")
    stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%S%fZ")
    scratch = args.scratch.resolve() / f"joint-{stamp}"
    print(f"Scratch and raw logs: {scratch}", flush=True)
    seed = PINS["baseline"]["seed"]
    entries = []
    lines = ["# Exact joint optimization", "", f"Linux-first benchmark: {platform.platform()}.",
             f"{args.repeat} measured processes per row; median [min, max]. Objective is (miss cost, version distance).",
             "", "| Workload | Solver | Solve + plan (ms) | Wall (s) | Peak RSS (MiB) | Objective |",
             "|---|---|---|---|---|---|"]
    for size in universe.SIZES:
        for bounded in (False, True):
            label = f"{size} / {'bounded' if bounded else 'lower-only'}"
            model = universe.generate(size, seed, bounded)
            rng = random.Random(f"{seed}:joint:{size}")
            costs = {name: {v: {"cached": rng.randrange(4) == 0, "cost": rng.randint(1, 100)}
                            for v in versions} for name, versions in model["packages"].items()}
            optimum = brute_force(model, costs) if size == "small" else None
            work = scratch / f"{size}-{int(bounded)}"
            universe.boba(work, model, f"{ARCH}-{TARGETS[SYSTEM]}")
            universe.save(work / "universe.json", model)
            universe.save(work / "costs.json", costs)
            for solver in ("pubgrub", "exact"):
                print(f"{label}: {solver}", flush=True)
                session = Session(solver, [str(args.exe.resolve())], work / solver)
                _, _, warm_lock = session.call([solver], cwd=work).partition("\n")
                samples = []
                for _ in range(args.repeat):
                    output, sample = session.call([solver], measured=True, cwd=work)
                    nanos, _, lock = output.partition("\n")
                    assert lock == warm_lock
                    packages = tomllib.loads(lock)["package"]
                    chosen = {p["name"]: p["version"] for p in packages if p["name"] != universe.ROOT}
                    if len(chosen) != len(packages) - 1:
                        raise ValueError("lock contains duplicate versions or omitted root")
                    samples.append(sample | {"solve_nanoseconds": int(nanos),
                                             "objective": objective(model, costs, chosen)})
                score = samples[0]["objective"]
                assert all(s["objective"] == score for s in samples)
                if optimum is not None and solver == "exact":
                    assert score == optimum, (label, score, optimum)
                    print(f"Brute-force optimum agrees: {score}", flush=True)
                wall = describe([s["seconds"] for s in samples])
                solve_ms = describe([s["solve_nanoseconds"] / 1e6 for s in samples])
                rss = describe([s["peak_rss_bytes"] / 2**20 if s["peak_rss_bytes"] is not None else None
                                for s in samples])
                row = f"| {label} | {solver} | {solve_ms} | {wall} | {rss} | {tuple(score)} |"
                lines.append(row)
                print(row, flush=True)
                entries.append({"workload": label, "solver": solver, "brute_force_optimum": optimum,
                                "samples": samples})
    stem = args.results / f"{date.today()}-{SYSTEM}-{ARCH}-joint"
    universe.save(stem.with_suffix(".json"), {"platform": platform.platform(), "seed": seed,
                  "repeat": args.repeat, "entries": entries})
    universe.dump(stem.with_suffix(".md"), "\n".join(lines) + "\n")


if __name__ == "__main__":
    main()
