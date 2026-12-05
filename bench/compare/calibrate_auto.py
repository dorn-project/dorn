#!/usr/bin/env python3
"""Fit the auto solve-time term and score predictions on held-out families."""

import argparse
from collections import Counter
from itertools import product
import json
from math import inf, isfinite, log
from pathlib import Path
from statistics import median


def estimate(features, params=None):
    candidates = features["candidates"]
    edges = features["edges"]
    density = edges / max(1, candidates)
    spread = features["spread"]
    sizes = features["components"]
    histogram = sizes if isinstance(sizes, dict) else Counter(sizes)
    components = sorted((int(size), count) for size, count in histogram.items())
    cost = 0.6 + 0.4 * spread / (8 + spread)
    if params is None:
        return (0.02 + 7e-6 * candidates + 0.34 * min(3, max(0.25, density)) * cost
                * sum(count * (size / 2000) ** 2.2 for size, count in components))
    scale, density_power, size_power = params
    return (0.02 + 8e-6 * candidates + 7e-6 * edges + 1e-4 * sum(count for _, count in components)
            + scale * (max(0.25, density) / 0.5) ** density_power * cost
            * sum(count * (size / 2000) ** size_power for size, count in components))


def misses(seconds, proof):
    return sum((seconds <= 0.6 * budget) != (proof <= budget) for budget in (1, 5, 30))


def fit(rows, features):
    def loss(params):
        estimates = [(estimate(features[name], params), proof) for name, proof in rows]
        return (sum(misses(seconds, proof) for seconds, proof in estimates),
                sum(log(seconds / proof) ** 2 for seconds, proof in estimates if isfinite(proof)))
    return min(product((0.035, 0.05, 0.065, 0.08, 0.10, 0.13, 0.20),
                       (0.5, 1, 1.5, 2), (1.5, 1.75, 2, 2.2)), key=loss)


def proof_time(graph):
    # Monolithic exact and the old decomposed auto path are both valid proofs.
    return min((median(sample["wall_seconds"] for sample in samples)
                for budget in graph["budgets"] for mode, samples in budget["solvers"].items()
                if mode in ("exact", "auto") and all(s["proven_optimal"] for s in samples)),
               default=inf)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("history", type=Path)
    parser.add_argument("features", type=Path)
    args = parser.parse_args()
    features = json.loads(args.features.read_text())
    old, new = features["before"], features["after"]
    history = json.loads(args.history.read_text())["graphs"]
    # The old exact solver falsely rejected conflicts. Its times are not labels.
    rows = [(graph["name"], proof_time(graph)) for graph in history
            if not graph["name"].startswith("conflicts-")]
    before = after = 0
    for name, proof in rows:
        family = name.rsplit("-", 1)[0]
        params = fit([(other, time) for other, time in rows
                      if other.rsplit("-", 1)[0] != family], new)
        previous, current = estimate(old[name]), estimate(new[name], params)
        first, second = misses(previous, proof), misses(current, proof)
        before += first
        after += second
        print(f"{name:16} proof {proof:6.2f}s; estimates {previous:6.2f}s -> {current:6.2f}s;"
              f" errors {first} -> {second}; fit {params}")
    print(f"Held-out budget errors: {before}/{len(rows)*3} -> {after}/{len(rows)*3}")
    production = fit([(name, proof) for name, proof in rows
                      if name not in ("chain-4000", "spack-1000")], new)
    print(f"Production fit (excludes chain-4000 and Spack): {production}")


if __name__ == "__main__":
    main()
