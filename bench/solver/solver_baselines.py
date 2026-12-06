#!/usr/bin/env python3
"""Compare independent exact solvers on serialized joint workloads (Linux)."""

import argparse
from importlib.metadata import version
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
from threading import Timer
import time

if __package__ in (None, ""):
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from bench.compare.run import PINS
from bench.solver.exact_adapters import ADAPTERS, Problem


PACKAGES = {"clingo": "clingo", "rc2": "python-sat"}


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
    expected = PINS["tools"][pin.replace("-", "_")]
    if version(pin) != expected:
        raise ValueError(f"{pin}: expected version {expected}")
    trial = Trial(seconds)
    trial.problem = Problem(json.loads((inputs / "universe.json").read_text()),
                            json.loads((inputs / "costs.json").read_text()))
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


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("inputs", type=Path)
    parser.add_argument("--worker", choices=ADAPTERS, required=True)
    parser.add_argument("--timeout", type=float, default=60)
    args = parser.parse_args()
    if args.timeout <= 0:
        parser.error("expected a positive timeout")
    worker(args.worker, args.inputs, args.timeout)


if __name__ == "__main__":
    main()
