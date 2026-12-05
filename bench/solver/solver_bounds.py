"""Run the 4,000-package, five-second bound and neighborhood experiments."""

import argparse
import json
from pathlib import Path
import random
import sys
import tomllib

if __package__ in (None, ""):
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from bench.solver.solver_baselines import measure, measure_process
from bench.solver.solver_gap import rust_trial
from bench.solver import universe


FAMILIES = ("hubs", "modular", "diamonds")
BUDGET = 5


def parse_bounds(output):
    cheap = 0
    lp = 0.0
    previous = 0
    complete = False
    solved = 0
    for line in output.splitlines(keepends=True):
        if not line.endswith("\n"):
            break
        if line == "done\n":
            complete = True
            break
        kind, value = line.split()
        if kind == "cheap":
            previous = int(value)
            cheap += previous
            lp += previous
        elif kind == "lp":
            lp += max(0, float(value) - previous)
            solved += 1
        else:
            raise ValueError(f"unexpected bounds event: {line}")
    return dict(cheap=cheap, lp=lp, complete=complete, lp_components=solved)


def incremental(exe, fixtures, output):
    rows = []
    for family in FAMILIES:
        original = fixtures / f"{family}-4000"
        [target] = tomllib.loads((original / "dorn.toml").read_text())["package"]["targets"]
        model = json.loads((original / "universe.json").read_text())
        costs = json.loads((original / "costs.json").read_text())
        source = output / f"{family}-previous"
        initial = rust_trial(exe, original, source, model, costs, "hybrid", BUDGET)
        if initial["status"] == "fallback":
            initial.update(family=family, percent=0, changed=0, repeat=1, mode="seed")
            rows.append(initial)
            print(json.dumps(initial), flush=True)
            continue
        if initial["status"] != "feasible":
            raise ValueError(f"no initial hybrid lock for {family}: {initial}")
        lines = (source / "events").read_text().splitlines(keepends=True)
        lock = "".join(lines[3:])
        prior = {p["name"]: p["version"] for p in tomllib.loads(lock)["package"]}
        rng = random.Random(f"20261204:{family}")
        roots = [name for name in model["roots"] if model["roots"][name] != [prior[name], prior[name]]]
        order = rng.sample(sorted(roots), len(roots))
        for percent in (1, 5):
            work = output / f"{family}-{percent}-fixture"
            roots = dict(model["roots"])
            changed = max(1, len(roots) * percent // 100)
            for name in order[:changed]:
                roots[name] = [prior[name], prior[name]]
            if len(order) < changed:
                raise ValueError(f"not enough direct dependencies for {family}")
            edited = dict(model, roots=roots)
            universe.dorn(work, edited, target)
            (work / "costs.json").write_text(json.dumps(costs))
            (work / "previous.lock").write_text(lock)
            for repeat in range(3):
                modes = ("hybrid", "warm")[::1 if repeat % 2 == 0 else -1]
                for mode in modes:
                    dest = output / f"{family}-{percent}-{repeat}-{mode}"
                    row = rust_trial(exe, work, dest, edited, costs, mode, BUDGET)
                    row.update(family=family, percent=percent, changed=changed, repeat=repeat + 1, mode=mode)
                    rows.append(row)
                    print(json.dumps(row), flush=True)
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("fixtures", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--stage", choices=("bounds", "neighborhoods", "incremental"), default="bounds")
    args = parser.parse_args()
    if not sys.platform.startswith("linux"):
        parser.error("requires Linux")
    args.fixtures = args.fixtures.resolve()
    args.output = args.output.resolve()
    args.output.mkdir()
    if args.stage == "incremental":
        rows = incremental(args.exe.resolve(), args.fixtures, args.output)
        (args.output / "incremental.json").write_text(json.dumps(rows, indent=2) + "\n")
        return
    rows = []
    for family in FAMILIES:
        work = args.fixtures / f"{family}-4000"
        model = json.loads((work / "universe.json").read_text())
        costs = json.loads((work / "costs.json").read_text())
        for repeat in range(3):
            if args.stage == "neighborhoods":
                modes = ["hybrid", "guided", "clingo", "clingo-bb", "rc2"]
                for mode in modes[repeat:] + modes[:repeat]:
                    output = args.output / f"{family}-{repeat}-{mode}"
                    row = (measure(work, mode, output, BUDGET) if mode.startswith("clingo") or mode == "rc2"
                           else rust_trial(args.exe.resolve(), work, output, model, costs, mode, BUDGET))
                    row.update(family=family, repeat=repeat + 1, mode=mode)
                    rows.append(row)
                    print(json.dumps(row), flush=True)
                continue
            output = args.output / f"{family}-{repeat}"
            code, wall, rss = measure_process([str(args.exe.resolve()), "bounds"], output,
                                              BUDGET, cwd=work)
            row = dict(family=family, repeat=repeat + 1, wall_seconds=wall,
                       peak_rss_bytes=rss, exit=code,
                       **parse_bounds((output / "events").read_text()))
            if code not in (0, 137):
                row["error"] = (output / "errors").read_text()
            rows.append(row)
            print(json.dumps(row), flush=True)
    (args.output / f"{args.stage}.json").write_text(json.dumps(rows, indent=2) + "\n")


if __name__ == "__main__":
    main()
