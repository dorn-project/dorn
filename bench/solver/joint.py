#!/usr/bin/env python3
"""Compare the two-candidate cache policy against exact version optimization."""

import random

from bench.compare import check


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
