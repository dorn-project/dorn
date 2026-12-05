#!/usr/bin/env python3
"""Compare independent exact solvers on serialized joint workloads (Linux)."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from importlib.metadata import version
import json
import os
from pathlib import Path
import signal
from statistics import median, median_low
import subprocess
import sys
from threading import Timer
import time
import tomllib

from exact_adapters import ADAPTERS, Problem
from verify_exact import load


HERE = Path(__file__).resolve().parent
PACKAGES = {"clingo": "clingo", "clingo-bb": "clingo", "rc2": "python-sat", "pb-exact": "exact",
            "z3": "z3-solver", "cp-sat": "ortools"}


class Trial:
    def __init__(self, timeout):
        self.start = time.perf_counter()
        self.deadline = self.start + timeout
        self.solve_start = None
        self.problem = None
        self.best = None
        self.last_bound = 0

    @staticmethod
    def emit(**data):
        print(json.dumps(data), flush=True)

    def remaining(self):
        return max(0, self.deadline - time.perf_counter())

    def encoded(self, unit, variables, constraints, byte_size=None):
        self.solve_start = time.perf_counter()
        self.emit(encoding_seconds=self.solve_start - self.start, unit=unit,
                  variables=variables, constraints=constraints, encoding_bytes=byte_size)

    def model(self, selected, *, first=True):
        elapsed = time.perf_counter() - self.solve_start
        score = self.problem.value(selected)
        if self.best is None and first:
            self.emit(first_solution_seconds=elapsed)
        if self.best is None or score < self.best:
            self.best = score
            self.emit(objective=score)

    def bound(self, unit, value, *, final=False):
        now = time.perf_counter()
        if final or now - self.last_bound >= 0.1:
            self.last_bound = now
            self.emit(best_bound={"unit": unit, "value": value})


def worker(solver, inputs, seconds):
    pin = PACKAGES[solver]
    expected = tomllib.loads((HERE / "versions.toml").read_text())["tools"][pin.replace("-", "_")]
    if version(pin) != expected:
        raise ValueError(f"{pin}: expected version {expected}")
    trial = Trial(seconds)
    trial.problem = Problem(load(inputs / "universe.json"), load(inputs / "costs.json"))
    status = ADAPTERS[solver](trial.problem, trial)
    if status == "optimal" and trial.best is None:
        raise ValueError("proof without a returned solution")
    trial.emit(status=status, proven_optimal=status == "optimal",
               solve_seconds=time.perf_counter() - trial.solve_start)


def measure(inputs, solver, output, seconds):
    argv = [sys.executable, "-B", str(Path(__file__).resolve()), str(inputs), "--worker", solver,
            "--timeout", str(max(seconds * 0.9, seconds - 0.75))]
    status, elapsed, rss = measure_process(argv, output, seconds)
    if status not in (0, 137):
        raise RuntimeError(f"{solver} worker exited {status}: {output / 'errors'}")
    result = {"status": "timeout", "proven_optimal": False, "wall_seconds": elapsed,
              "peak_rss_bytes": rss}
    for line in (output / "events").read_text().splitlines():
        try:
            result.update(json.loads(line))
        except json.JSONDecodeError:
            if status != 137 or line.endswith("}"):
                raise
    if status == 137 and "encoding_seconds" in result:
        result["solve_seconds"] = seconds - result["encoding_seconds"]
    return result


def measure_process(argv, output, seconds, *, cwd=None, finish_baseline=False):
    output.mkdir(parents=True, exist_ok=True)
    argv = ["/usr/bin/time", "-f", "%M", "-o", str(output / "rss"), *argv]
    events = output / "events"
    with events.open("w") as stream, (output / "errors").open("w") as errors:
        started = time.perf_counter()
        process = subprocess.Popen(argv, cwd=cwd or output, stdout=stream, stderr=errors)

        def stop():
            # Let GNU time reap the solver and record RSS even on timeout.
            try:
                child_ids = Path(f"/proc/{process.pid}/task/{process.pid}/children").read_text().split()
            except FileNotFoundError:
                return
            for child in child_ids:
                try:
                    os.kill(int(child), signal.SIGKILL)
                except ProcessLookupError:
                    pass

        def deadline():
            if finish_baseline:
                with events.open("rb") as output_stream:
                    first = output_stream.readline()
                if not (first.startswith(b"fallback ") and first.endswith(b"\n")):
                    return
            stop()

        timers = [Timer(max(0, seconds - (time.perf_counter() - started)), deadline)]
        if finish_baseline:
            timers.append(Timer(seconds + 60, stop))
        for timer in timers:
            timer.start()
        try:
            status = process.wait()
            elapsed = time.perf_counter() - started
        finally:
            for timer in timers:
                timer.cancel()
            for timer in timers:
                timer.join()
    rss = int((output / "rss").read_text().splitlines()[-1]) * 1024
    return status, elapsed, rss


def summarize(report, rows):
    def metric(samples, field, factor=1):
        values = [sample[field] for sample in samples if sample.get(field) is not None]
        return f"{median(values) / factor:.3f}" if values else "—"

    text = [
        "# Joint solver baselines", "",
        f"{report['repeat']} repeats, {report['timeout_seconds']:g} s wall limit; "
        f"independent exact trials used up to {report['jobs']} concurrent isolated processes. Times and RSS are medians; "
        "objectives are lexicographic median-low among available incumbents.",
        "Bounds shown for timeouts are median-low in their native units. "
        "Solve times for externally stopped runs are cutoff estimates. "
        "A dash means not measured or no incumbent/proof.",
        "PubGrub, ExactSolver, and LNS rows come from the earlier serial LNS benchmark; "
        "their in-process times do not isolate encoding.", "",
        "| Workload | Solver | Encode s | Variables / rows | Solve s | Wall s | RSS MiB | First s | Objective | Proved / timeout | Timeout bound | Gap |",
        "|---|---|---:|---:|---:|---:|---:|---:|---|---:|---|---|",
    ]
    if notes := report.get("measurement_notes"):
        text[6:6] = notes + [""]
    for workload, entries in rows.items():
        proven = {tuple(s["objective"]) for samples in entries.values() for s in samples if s["proven_optimal"]}
        feasible = [tuple(s["objective"]) for samples in entries.values() for s in samples if "objective" in s]
        if len(proven) > 1 or (proven and min(feasible) < min(proven)):
            raise ValueError(f"{workload}: inconsistent optimum: {proven}; best feasible: {min(feasible)}")
        optimum = min(proven) if proven else None
        for solver, samples in entries.items():
            scores = [tuple(s["objective"]) for s in samples if "objective" in s]
            score = median_low(scores) if scores else None
            gap = tuple(a - b for a, b in zip(score, optimum)) if score is not None and optimum is not None else None
            bounds = [s["best_bound"] for s in samples if s["status"] == "timeout" and "best_bound" in s]
            bound = median_low([s["value"] for s in bounds]) if bounds else None
            enc = next((s for s in samples if "variables" in s), None)
            text.append("| " + " | ".join(map(str, [
                workload, solver, metric(samples, "encoding_seconds"),
                f"{enc['variables']} / {enc['constraints']}" if enc else "—",
                metric(samples, "solve_seconds"), metric(samples, "wall_seconds"),
                metric(samples, "peak_rss_bytes", 2**20), metric(samples, "first_solution_seconds"),
                score if score is not None else "—",
                f"{sum(s['proven_optimal'] for s in samples)} / {sum(s['status']=='timeout' for s in samples)}",
                f"{bound} {bounds[0]['unit']}" if bounds else "—", gap if gap is not None else "—",
            ])) + " |")
            report["entries"].append(dict(workload=workload, solver=solver, samples=samples,
                                          optimum=optimum, gap=gap))
    if any("spack" in entries for entries in rows.values()):
        text += [
            "", "## Spack breakdown", "",
            "Native timers and spec counts are medians over completed trials. Builds count non-external, non-reused "
            "nodes (including the root, marker misses, and any non-external implicit specs). Reuse counts marker hashes "
            "found in the synthetic DB. No actual binaries were built or installed.",
            "", "| Workload | Completed / attempted | Errors | Setup s | Load s | Ground s | Solve s | Construct specs s | Builds | Reused markers | Marker builds | Implicit specs |",
            "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|",
        ]
        for workload, entries in rows.items():
            if "spack" not in entries:
                continue
            trials = entries["spack"]
            completed = [s for s in trials if s["status"] == "feasible"]
            phases = [s["spack_phases_seconds"] for s in completed]
            times = [metric(phases, phase) for phase in
                     ("setup", "load", "ground", "solve", "construct_specs")]
            counts = [str(median(s[field] for s in completed)) if completed else "—"
                      for field in ("spack_builds", "spack_reused", "cache_markers_built", "implicit_specs")]
            errors = sum(s["status"] == "error" for s in trials)
            text.append("| " + " | ".join([workload, f"{len(completed)} / {len(trials)}",
                                            str(errors), *times, *counts]) + " |")
    return "\n".join(text) + "\n"


def write_report(output, report, rows):
    table = summarize(report, rows)
    output.with_suffix(".json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    output.with_suffix(".md").write_text(table, encoding="utf-8")


def report_rows(report):
    rows = {}
    for entry in report["entries"]:
        rows.setdefault(entry["workload"], {})[entry["solver"]] = entry["samples"]
    return rows


def add_resolvo(report, resolvo, output):
    for field in ("repeat", "timeout_seconds", "seed", "platform"):
        if report[field] != resolvo[field]:
            raise ValueError(f"Resolvo report has different {field}")
    rows = report_rows(report)
    seen = set()
    for entry in resolvo["entries"]:
        workload = entry["workload"]
        if (entry["solver"] != "resolvo" or workload not in rows or workload in seen
                or len(entry["samples"]) + entry["timeouts"] != report["repeat"]):
            raise ValueError(f"unexpected Resolvo trial count or workload: {workload}")
        seen.add(workload)
        rows[workload]["resolvo"] = [
            dict(sample, status="feasible", proven_optimal=False, wall_seconds=sample["seconds"])
            for sample in entry["samples"]
        ] + [dict(status="timeout", proven_optimal=False, wall_seconds=report["timeout_seconds"])
             for _ in range(entry["timeouts"])]
    if seen != rows.keys():
        raise ValueError("missing Resolvo workloads")
    report["entries"] = []
    report["resolvo_version"] = tomllib.loads((HERE / "versions.toml").read_text(encoding="utf-8"))["tools"]["resolvo"]
    notes = report.setdefault("measurement_notes", [])
    note = ("Resolvo ran serially, newest-first, and did not optimize the joint objective. "
            "Its encoding counts candidate releases and requirements.")
    if note not in notes:
        notes.append(note)
    write_report(output, report, rows)


def add_spack(report, spack, output):
    for field in ("repeat", "timeout_seconds", "seed", "platform"):
        if report[field] != spack[field]:
            raise ValueError(f"Spack report has different {field}")
    rows = report_rows(report)
    seen = set()
    for entry in spack["entries"]:
        workload, samples = entry["workload"], entry["samples"]
        cutoff = workload.startswith("4000 /") and samples and samples[-1]["status"] in {"timeout", "error"}
        if (entry["solver"] != "spack" or workload not in rows or workload in seen
                or len(samples) != report["repeat"] and not (cutoff and len(samples) < report["repeat"])):
            raise ValueError(f"unexpected Spack trial count or workload: {workload}")
        seen.add(workload)
        rows[workload]["spack"] = samples
    if seen != rows.keys():
        raise ValueError("missing Spack workloads")
    report["entries"] = []
    report["spack_revision"] = spack["spack_revision"]
    note = ("Spack ran serially and used its native objective with metadata-only cache markers; "
            "the shared objective and gap are scored afterward. See also the Spack breakdown.")
    notes = report.setdefault("measurement_notes", [])
    if note not in notes:
        notes.append(note)
    if any(s["status"] == "error" for samples in rows.values() for s in samples["spack"]):
        notes.append("Spack process errors are counted separately from timeouts below; "
                     "the raw JSON records their diagnostics.")
    write_report(output, report, rows)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("inputs", type=Path)
    parser.add_argument("--worker", choices=ADAPTERS)
    parser.add_argument("--timeout", type=float, default=60)
    parser.add_argument("--repeat", type=int, default=5)
    parser.add_argument("--jobs", type=int, default=1)
    parser.add_argument("--boba", type=Path)
    merge = parser.add_mutually_exclusive_group()
    merge.add_argument("--add-resolvo", type=Path, metavar="JOINT_REPORT",
                        help="merge a serial Resolvo report into an existing report (inputs)")
    merge.add_argument("--add-spack", type=Path, metavar="JOINT_REPORT",
                        help="merge a serial Spack report into an existing report (inputs)")
    parser.add_argument("--output", type=Path)
    parser.add_argument("--scratch", type=Path)
    args = parser.parse_args()
    if args.worker:
        return worker(args.worker, args.inputs, args.timeout)
    if solver_report := args.add_resolvo or args.add_spack:
        if not args.output:
            parser.error("merging a solver report requires --output")
        args.output.parent.mkdir(parents=True, exist_ok=True)
        add_solver = add_resolvo if args.add_resolvo else add_spack
        return add_solver(load(args.inputs), load(solver_report), args.output)
    if not all((args.boba, args.output, args.scratch)) or min(args.jobs, args.repeat, args.timeout) <= 0:
        parser.error("expected positive jobs/repeat/timeout and --boba, --output, --scratch")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    baseline = load(args.boba)
    if baseline["repeat"] != args.repeat or baseline["timeout_seconds"] != args.timeout:
        raise ValueError("Boba report uses a different trial count or timeout")
    rows, paths = {}, {}
    for row in baseline["entries"]:
        solver, workload = row["solver"], row["workload"]
        if solver not in ("pubgrub", "exact", "lns-5s"):
            continue
        if workload not in paths:
            size, kind = workload.split(" / ")
            bounded = kind == "bounded"
            path = args.inputs.resolve() / f"{size}-{int(bounded)}"
            fixture = load(path / "universe.json")
            if (fixture["size"], fixture["bounded"], fixture["seed"]) != (size, bounded, baseline["seed"]):
                raise ValueError(f"input does not match Boba report: {path}")
            paths[workload] = path
        rows.setdefault(workload, {})[solver] = [
            dict(sample, status="optimal" if solver == "exact" else "feasible",
                 proven_optimal=solver == "exact", wall_seconds=sample["seconds"],
                 solve_seconds=sample["solve_nanoseconds"] / 1e9) for sample in row["samples"]
        ] + [dict(status="timeout", proven_optimal=False, wall_seconds=args.timeout)
             for _ in range(row["timeouts"])]

    with ThreadPoolExecutor(max_workers=args.jobs) as pool:
        tasks = []
        for workload, path in paths.items():
            for repeat in range(args.repeat):
                for solver in ADAPTERS:
                    scratch = args.scratch.resolve() / path.name / solver / str(repeat)
                    tasks.append((workload, solver, pool.submit(measure, path, solver, scratch, args.timeout)))
        for workload, solver, future in tasks:
            trial = future.result()
            rows[workload].setdefault(solver, []).append(trial)
            print(workload, solver, trial["status"], trial.get("objective"), flush=True)
    report = dict(platform=baseline["platform"], seed=baseline["seed"], repeat=args.repeat,
                  timeout_seconds=args.timeout, jobs=args.jobs, entries=[])
    write_report(args.output, report, rows)


if __name__ == "__main__":
    main()
