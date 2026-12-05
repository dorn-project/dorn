"""Run the five-repeat serial LNS, Clingo, and RC2 comparison on Linux."""

import argparse
from datetime import datetime, timezone
import json
from pathlib import Path
import platform
import sys
import tomllib

if __package__ in (None, ""):
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from bench.solver.joint import generate_costs, objective
from bench.compare.run import ARCH, PINS, REPO, SYSTEM, TARGETS, Session
from bench.solver.solver_baselines import measure
from bench.solver import universe


LNS = ("lns-1s", "guided-lns-1s", "lns-5s", "guided-lns-5s")


def lns_trial(session, work, name, seed, timeout, model, costs):
    mode, budget = name.rsplit("-", 1)
    args = [mode, budget[:-1]]
    if mode == "lns":
        args.append(seed)
    output, timing = session.call(args, measured=True, cwd=work, timeout=timeout)
    nanos, encoded, lock = output.split("\n", 2)
    variants = json.loads(encoded)
    packages = tomllib.loads(lock)["package"]
    chosen = {p["name"]: p["version"] for p in packages if p["name"] != universe.ROOT}
    if len(chosen) != len(packages) - 1 or set(variants) != set(chosen):
        raise ValueError("lock must contain the root and one variant per package")
    for package in packages:
        name, version = package["name"], package["version"]
        deps = model["roots"] if name == universe.ROOT else model["packages"][name][version]
        actual = {dep["name"]: dep["version"] for dep in package.get("dependency", [])}
        if actual != {dep: chosen[dep] for dep in deps}:
            raise ValueError(f"incorrect locked dependencies for {name}")
    return dict(status="feasible", proven_optimal=False,
                solve_seconds=int(nanos) / 1e9, wall_seconds=timing["seconds"],
                peak_rss_bytes=timing["peak_rss_bytes"],
                objective=objective(model, costs, chosen, variants))


def run(scratch, exe, sizes, repeat):
    seed, timeout = PINS["baseline"]["seed"], 60
    report = dict(seed=seed, platform=platform.platform(), timeout_seconds=timeout, repeat=repeat, entries=[])
    for size in sizes:
        for bounded in (False, True):
            workload = f"{size} / {'bounded' if bounded else 'lower-only'}"
            model = universe.generate(size, seed, bounded)
            costs = generate_costs(model, seed, size)
            work = scratch / f"{size}-{int(bounded)}"
            universe.dorn(work, model, f"{ARCH}-{TARGETS[SYSTEM]}")
            universe.save(work / "universe.json", model)
            universe.save(work / "costs.json", costs)
            sessions = {name: Session(name, [exe], work / name) for name in LNS}
            rows = {name: [] for name in (*LNS, "clingo", "rc2")}
            for nth in range(repeat):
                for name, samples in rows.items():
                    if name in sessions:
                        sample = lns_trial(sessions[name], work, name, seed, timeout, model, costs)
                    else:
                        sample = measure(work, name, work / name / str(nth), timeout)
                    samples.append(sample)
                    print(workload, nth + 1, name, sample["status"], sample.get("objective"), flush=True)
            report["entries"].extend(dict(workload=workload, solver=name, samples=samples)
                                     for name, samples in rows.items())
            universe.save(scratch / "report.json", report)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--scratch", type=Path, default=Path.home() / "dorn-compare-runs")
    parser.add_argument("--exe", type=Path, default=REPO / "target/release/examples/joint_bench")
    args = parser.parse_args()
    stamp = datetime.now(timezone.utc).strftime("guided-lns-%Y%m%dT%H%M%S%fZ")
    scratch = args.scratch.resolve() / stamp
    print(f"Scratch and report: {scratch}", flush=True)
    run(scratch, args.exe.resolve(), universe.SCALING_SIZES, 5)


if __name__ == "__main__":
    main()
