#!/usr/bin/env python3
"""Independently verify joint benchmark optima with OR-Tools CP-SAT."""

import argparse
import json
from pathlib import Path
import time


def version_key(version):
    return tuple(map(int, version.split(".")))


def optimum(universe, costs, timeout=60):
    from ortools.sat.python import cp_model

    deadline = time.monotonic() + timeout
    packages = universe["packages"]
    # Every package in these workloads is required through the dependency chain.
    required = set(universe["roots"])
    pending = list(required)
    while pending:
        name = pending.pop()
        versions = packages[name]
        if not versions:
            raise ValueError(f"{name}: no versions")
        common = set.intersection(*(set(deps) for deps in versions.values()))
        pending.extend(common - required)
        required.update(common)
    if required != packages.keys():
        raise ValueError("expected every package to be mandatory in this workload")

    model = cp_model.CpModel()
    choices = {name: {v: model.new_bool_var(f"{name}@{v}") for v in versions}
               for name, versions in packages.items()}
    for versions in choices.values():
        model.add_exactly_one(versions.values())

    def allowed(name, bounds):
        lower, upper = bounds
        for version, selected in choices[name].items():
            key = version_key(version)
            if version_key(lower) <= key and (upper is None or key <= version_key(upper)):
                yield selected

    for name, bounds in universe["roots"].items():
        model.add_bool_or(allowed(name, bounds))
    for name, versions in packages.items():
        for version, dependencies in versions.items():
            for dependency, bounds in dependencies.items():
                model.add_bool_or(allowed(dependency, bounds)).only_enforce_if(choices[name][version])

    misses = []
    relaxed = []
    for name, versions in choices.items():
        for version, selected in versions.items():
            variants = []
            for entry in costs[name][version]:
                variant = model.new_bool_var(f"{name}@{version}:{entry['name']}")
                variants.append(variant)
                profiles = entry["cached_abis"]
                # Fixture oracle: alternate_cxx differs only in C++ standard;
                # incompatible_compiler is never reusable.
                if "exact" not in profiles:
                    if entry["c_only"] and "alternate_cxx" in profiles:
                        relaxed.append(variant)
                    else:
                        misses.append(entry["cost"] * variant)
            model.add(sum(variants) == selected)
    distance = sum(rank * versions[v] for versions in choices.values()
                   for rank, v in enumerate(sorted(versions, key=version_key, reverse=True)))
    solver = cp_model.CpSolver()
    solver.parameters.num_search_workers = 1

    def minimize(expression):
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise TimeoutError("CP-SAT workload deadline exhausted")
        solver.parameters.max_time_in_seconds = remaining
        model.minimize(expression)
        status = solver.solve(model)
        if status in (cp_model.FEASIBLE, cp_model.UNKNOWN):
            raise TimeoutError("CP-SAT did not prove optimality within the time limit")
        if status != cp_model.OPTIMAL:
            raise ValueError(f"CP-SAT did not prove optimality: {solver.status_name(status)}")
        return solver.value(expression)

    minimum_cost = minimize(sum(misses))
    model.add(sum(misses) == minimum_cost)
    minimum_relaxations = minimize(sum(relaxed))
    model.add(sum(relaxed) == minimum_relaxations)
    return minimum_cost, minimum_relaxations, minimize(distance)


def load(path):
    return json.loads(path.read_text(encoding="utf-8"))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scratch", type=Path, help="joint.py scratch directory printed for this run")
    parser.add_argument("report", type=Path, help="joint.py JSON report from the same run")
    parser.add_argument("--timeout", type=float, default=60, help="seconds per workload, across all three objectives")
    args = parser.parse_args()
    report = load(args.report)
    exact = {}
    for row in report["entries"]:
        if row["solver"] == "exact":
            scores = {tuple(sample["objective"]) for sample in row["samples"]}
            if len(scores) > 1 or (not scores and not row.get("timeouts")) or row["workload"] in exact:
                raise ValueError(f"missing or inconsistent ExactSolver scores: {row['workload']}")
            exact[row["workload"]] = scores.pop() if scores else None
    if not exact or args.timeout <= 0:
        parser.error("expected ExactSolver workloads and a positive timeout")

    print("| Workload | ExactSolver | CP-SAT | CP-SAT seconds | Verdict |", flush=True)
    print("|---|---:|---:|---:|---|", flush=True)
    mismatch = False
    for workload, expected in exact.items():
        size, label = workload.split(" / ")
        bounded = label == "bounded"
        work = args.scratch / f"{size}-{int(bounded)}"
        universe = load(work / "universe.json")
        if (universe["size"], universe["seed"], universe["bounded"]) != (size, report["seed"], bounded):
            raise ValueError(f"workload does not match the report: {work}")
        started = time.monotonic()
        try:
            actual = optimum(universe, load(work / "costs.json"), args.timeout)
        except TimeoutError:
            actual, verdict = "—", "CP-SAT timed out"
        else:
            verdict = "ExactSolver timed out" if expected is None else "match" if expected == actual else "MISMATCH"
            mismatch |= verdict == "MISMATCH"
        elapsed = time.monotonic() - started
        print(f"| {workload} | {expected if expected is not None else '—'} | {actual} | {elapsed:.3f} | {verdict} |", flush=True)
    return int(mismatch)


if __name__ == "__main__":
    raise SystemExit(main())
