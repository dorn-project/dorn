"""Measure the pinned Spack concretizer with synthetic cache-marker reuse."""

import argparse
from datetime import datetime, timezone
import json
import platform
from pathlib import Path
import re
import subprocess
import sys

if __package__ in (None, ""):
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from bench.compare.run import PINS, Failed, Session
from bench.solver import universe
from bench.solver.joint import generate_costs, objective, variant_cost


SOLVER = "spack"
VARIANTS = {False: "default", True: "tuned"}


def cache_entries(costs):
    return [(f"{name}-cache", version, "+tuned" if entry["name"] == "tuned" else "~tuned")
            for name, releases in costs.items() for version, entries in releases.items()
            for entry in entries if variant_cost(entry)[0] == 0]


def decode(output, model, costs, registered):
    timing, _, spec = output.partition("{")
    nodes = json.loads("{" + spec)["spec"]["nodes"]
    phases = {name: float(value) * {"s": 1, "ms": 1e-3, "us": 1e-6, "ns": 1e-9}[unit]
              for name, value, unit in re.findall(
                  r"^\s*(setup|load|ground|solve|construct_specs|total)\s+([\d.]+)\s*(s|ms|us|ns)\s*$",
                  timing, re.M)}
    if not {"setup", "ground", "solve"} <= phases.keys():
        raise ValueError(f"missing Spack solve timers: {timing!r}")
    packages = {n["name"]: n for n in nodes if n["name"] in model["packages"]}
    markers = {n["name"]: n for n in nodes if n["name"].endswith("-cache")}
    if len(markers) != len(packages) or len(nodes) != len({n["name"] for n in nodes}):
        raise ValueError("expected one cache marker per package and no duplicate spec names")
    chosen = {name: n["version"] for name, n in packages.items()}
    variants = {name: VARIANTS[n["parameters"]["tuned"]] for name, n in packages.items()}
    root = next(n for n in nodes if n["name"] == universe.ROOT)
    projected = {**packages, universe.ROOT: root}
    for name, node in projected.items():
        deps = model["roots"] if name == universe.ROOT else model["packages"][name][chosen[name]]
        expected = {dep: packages[dep]["hash"] for dep in deps}
        if name != universe.ROOT:
            marker = f"{name}-cache"
            expected[marker] = markers[marker]["hash"]
        actual = {edge["name"]: edge["hash"] for edge in node.get("dependencies", [])
                  if edge["name"] in packages or edge["name"] in markers}
        if actual != expected:
            raise ValueError(f"incorrect abstract dependency projection for {name}")
    reused = 0
    for name, version in chosen.items():
        marker = markers[f"{name}-cache"]
        if (marker["version"], VARIANTS[marker["parameters"]["tuned"]]) != (version, variants[name]):
            raise ValueError(f"cache marker disagrees with {name}")
        if marker["hash"] in registered:
            entry = next(entry for entry in costs[name][version] if entry["name"] == variants[name])
            if variant_cost(entry)[0]:
                raise ValueError(f"uncached selection reused a marker for {name}")
            reused += 1
    return dict(encoding_seconds=phases["setup"], solve_seconds=phases["solve"],
                spack_phases_seconds=phases, spack_reused=reused,
                spack_builds=sum("external" not in node for node in nodes) - reused,
                cache_markers_built=len(markers) - reused,
                implicit_specs=len(nodes) - len(markers) - len(packages) - 1,
                objective=objective(model, costs, chosen, variants))


def trials(command, work, size, bounded, seed, repeat, timeout):
    model = universe.generate(size, seed, bounded)
    costs = generate_costs(model, seed, size)
    session = Session(SOLVER, command, work)
    universe.spack(work, model, cache_markers=True)
    session.spack_config(repo=work / "repo")
    config = Path(session.env["SPACK_USER_CONFIG_PATH"])
    universe.dump(config / "mirrors.yaml", "mirrors:: {}\n")
    universe.dump(config / "upstreams.yaml", "upstreams:: {}\n")
    session.env["SPACK_DISABLE_LOCAL_CONFIG"] = "1"
    args = ["--no-env", "-C", config]

    # A native leaf solve supplies the compiler, architecture and implicit runtime edges.
    template = work / "template.json"
    leaf = f"{next(iter(model['packages']))}-cache"
    universe.dump(template, session.call([*args, "spec", "--json", leaf]))
    hits = work / "cache-entries.json"
    entries = cache_entries(costs)
    universe.save(hits, entries)
    helper = Path(__file__).resolve().with_name("spack_cache_db.py")
    registered = set(json.loads(session.call([*args, "python", helper, template, hits])))
    if len(registered) != len(entries):
        raise ValueError("failed to register all cache markers")
    args = [*args, "-c", "concretizer:reuse:true", "solve", "--timers", "--show=solutions",
            "--json", universe.ROOT]
    timed_command = ["timeout", "--verbose", "--kill-after=1s", f"{timeout}s", *command]
    samples = []
    for _ in range(repeat):
        try:
            output, sample = session.call(args, measured=True, external=timed_command, timeout=timeout + 5)
        except Failed as error:
            if error.sample is None:
                raise
            stderr = (work / f"{session.serial:02d}.stderr").read_text()
            timed_out = "timeout: sending signal TERM to command" in stderr
            sample = error.sample
            samples.append(dict(status="timeout" if timed_out else "error", proven_optimal=False,
                                wall_seconds=sample["seconds"], peak_rss_bytes=sample["peak_rss_bytes"],
                                diagnostic=str(error)))
            if size == "4000":
                break
        else:
            samples.append(decode(output, model, costs, registered) | dict(
                status="feasible", proven_optimal=False, wall_seconds=sample["seconds"],
                peak_rss_bytes=sample["peak_rss_bytes"]))
    return samples


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tools", type=Path, default=Path.home() / "dorn-compare-tools")
    parser.add_argument("--scratch", type=Path, default=Path.home() / "dorn-compare-runs")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--repeat", type=int, default=5)
    parser.add_argument("--sizes", nargs="+", choices=universe.SIZES | universe.SCALING_SIZES,
                        default=list(universe.SIZES | universe.SCALING_SIZES))
    args = parser.parse_args()
    if args.repeat < 1:
        parser.error("--repeat must be positive")
    revision = PINS["spack"]["commit"]
    tools = args.tools.resolve()
    checkout = tools / "spack"
    if subprocess.check_output(["git", "-C", checkout, "rev-parse", "HEAD"], text=True).strip() != revision:
        parser.error(f"expected pinned Spack revision {revision}")
    command = [tools / "venv/bin/python", checkout / "bin/spack"]
    scratch = args.scratch.resolve() / datetime.now(timezone.utc).strftime("spack-joint-%Y%m%dT%H%M%S%fZ")
    print(f"Scratch and raw logs: {scratch}", flush=True)
    seed, timeout = PINS["baseline"]["seed"], 60
    report = dict(platform=platform.platform(), seed=seed, timeout_seconds=timeout,
                  repeat=args.repeat, spack_revision=revision, entries=[])
    for size in args.sizes:
        for bounded in (False, True):
            workload = f"{size} / {'bounded' if bounded else 'lower-only'}"
            samples = trials(command, scratch / f"{size}-{int(bounded)}", size, bounded,
                             seed, args.repeat, timeout)
            report["entries"].append(dict(workload=workload, solver=SOLVER, samples=samples))
            universe.save(args.output, report)
            print(workload, [sample.get("diagnostic", sample["status"]) for sample in samples], flush=True)


if __name__ == "__main__":
    main()
