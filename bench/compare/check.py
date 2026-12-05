"""Check a normalized result against the universe, independently of all resolvers."""

import argparse
import json
from pathlib import Path


def validate(universe, chosen):
    def parse(v):
        return tuple(map(int, v.split(".")))

    packages = universe["packages"]
    visited = set()
    pending = [("root", universe["roots"])]
    while pending:
        parent, deps = pending.pop()
        for name, (lo, hi) in deps.items():
            v = chosen.get(name)
            if v is None or v not in packages.get(name, {}):
                raise ValueError(f"{parent} requires {name}; missing or unknown version: {v}")
            if parse(v) < parse(lo) or (hi is not None and parse(v) > parse(hi)):
                raise ValueError(f"{parent} requires {name} in [{lo}, {hi}]; selected {v}")
            if name not in visited:
                visited.add(name)
                pending.append((f"{name}@{v}", packages[name][v]))
    if visited != set(chosen):
        raise ValueError(f"unexpected packages: {sorted(set(chosen) - visited)}")
    distance = 0
    for name, v in chosen.items():
        latest_first = sorted(packages[name], key=parse, reverse=True)
        distance += latest_first.index(v)
    return {"packages": len(chosen), "version_distance": distance}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("universe", type=Path)
    parser.add_argument("solution", type=Path)
    args = parser.parse_args()
    print(json.dumps(validate(json.loads(args.universe.read_text()), json.loads(args.solution.read_text()))))


if __name__ == "__main__":
    main()
