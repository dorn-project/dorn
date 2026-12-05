#!/usr/bin/env python3
"""Evaluate LP dispatch without using the held-out family's solver outcomes."""

import argparse
from collections import Counter
from itertools import product
import json
from pathlib import Path
from statistics import median_low
import sys

if __package__ in (None, ""):
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from bench.solver.calibrate_auto import estimate


FALLBACK = {"fallback", "timeout", "error"}


def objective(samples):
    scores = [tuple(row["objective"]) for row in samples if "objective" in row]
    return median_low(scores) if scores else (float("inf"),)


def losses(samples):
    return sum(row["status"] in FALLBACK for row in samples)


def cells(history, features):
    for graph in history["graphs"]:
        name = graph["name"]
        model = features[name]
        if isinstance(model["components"], list):
            model = dict(model, components=Counter(model["components"]))
        for block in graph["budgets"]:
            budget = block["seconds"]
            results = block["solvers"]
            selected = ("auto" if estimate(model, (0.20, 0.5, 1.5)) <= 0.6 * budget
                        else "core")
            density = model["edges"] / max(1, model["candidates"])
            yield name, budget, density, selected, results


def dispatch(cell, rule):
    _, budget, density, selected, _ = cell
    minimum_budget, minimum_density = rule
    if selected == "core" and budget >= minimum_budget and density >= minimum_density:
        return "lp"
    return selected


def compare(rows, rule):
    worse = better = failures = 0
    for cell in rows:
        _, _, _, baseline, results = cell
        old, new = results[baseline], results[dispatch(cell, rule)]
        failures += losses(new) - losses(old)
        worse += objective(new) > objective(old)
        better += objective(new) < objective(old)
    return worse, better, failures


def fit(rows):
    # Prefer no change on ties, and reject rules that increased training fallbacks.
    disabled = (float("inf"), 0)
    rules = [disabled, *product((1, 5, 30), (0, 0.5, 1, 1.5))]
    eligible = [(worse, -better, rule) for rule in rules
                for worse, better, failures in [compare(rows, rule)] if failures <= 0]
    return min(eligible, key=lambda item: item[:2])[2]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("history", type=Path)
    parser.add_argument("features", type=Path)
    args = parser.parse_args()
    features = json.loads(args.features.read_text())
    rows = list(cells(json.loads(args.history.read_text()), features.get("after", features)))
    before = after = worse = better = delta = 0
    for family in sorted({cell[0].rsplit("-", 1)[0] for cell in rows}):
        held = [cell for cell in rows if cell[0].rsplit("-", 1)[0] == family]
        rule = fit([cell for cell in rows if cell[0].rsplit("-", 1)[0] != family])
        print(f"{family}: rule={rule}, dispatch={[dispatch(cell, rule) for cell in held]}, "
              f"worse/better/fallback delta={compare(held, rule)}")
        bad, good, failures = compare(held, rule)
        worse += bad
        better += good
        delta += failures
        for cell in held:
            _, _, _, baseline, results = cell
            best = min(objective(results[mode]) for mode in {baseline, "core", "lp"})
            before += objective(results[baseline]) > best
            after += objective(results[dispatch(cell, rule)]) > best
    print(f"Held-out oracle misses: {before}/{len(rows)} -> {after}/{len(rows)}")
    print(f"Held-out vs exact/blocker: {better} better, {worse} worse; fallback delta {delta:+d}")


if __name__ == "__main__":
    main()
