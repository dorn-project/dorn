"""Self-check the independent exact encodings with the pinned solver environment."""

from pathlib import Path
from tempfile import TemporaryDirectory
import json
import sys
import unittest

from bench.solver.solver_baselines import ADAPTERS, measure, measure_process


class BaselinesTest(unittest.TestCase):
    @unittest.skipUnless(sys.platform.startswith("linux"), "requires Linux /proc and GNU time")
    def test_deadline_finishes_late_fallback_but_caps_optimization(self):
        with TemporaryDirectory() as scratch:
            path = Path(scratch)
            late = "import time; time.sleep(.3); print('fallback {}', flush=True)"
            ready = "import time; print('fallback {}', flush=True); time.sleep(5)"
            status, _, _ = measure_process([sys.executable, "-c", late], path / "late", .1,
                                            finish_baseline=True)
            self.assertEqual(status, 0)
            self.assertEqual((path / "late" / "events").read_text(), "fallback {}\n")
            status, _, _ = measure_process([sys.executable, "-c", ready], path / "ready", 1,
                                            finish_baseline=True)
            self.assertEqual(status, 137)
            status, _, _ = measure_process([sys.executable, "-c", "raise SystemExit(3)"],
                                            path / "error", 1, finish_baseline=True)
            self.assertEqual(status, 3)

    @unittest.skipUnless(sys.platform.startswith("linux"), "requires Linux /proc and GNU time")
    def test_joint_encodings(self):
        a, b, c = "1.0.0", "2.0.0", "3.0.0"
        packages = {"root": {a: {"dep": [a, a]}, b: {"dep": [b, b]}, c: {"dep": [c, c]}},
                    "dep": {a: {}, b: {}, c: {}}}

        def variant(name, abis=(), c_only=False):
            return dict(name=name, cost=19, cached_abis=abis, c_only=c_only)

        exact = variant("exact", ["alternate_cxx", "exact"], True)
        costs = {"root": {a: [exact], b: [variant("relaxed", ["alternate_cxx"], True)],
                          c: [variant("miss", ["incompatible_compiler", "alternate_cxx"])]},
                 "dep": {a: [variant("miss"), exact], b: [exact], c: [exact]}}
        cases = [
            ("normal", dict(packages=packages, roots={"root": [a, None]}), costs, "optimal", [0, 0, 4]),
            ("empty", dict(packages={}, roots={}), {}, "optimal", [0, 0, 0]),
            ("infeasible", dict(packages=packages, roots={"root": ["4.0.0", None]}), costs, "infeasible", None),
        ]
        with TemporaryDirectory() as scratch:
            for label, universe, entries, status, objective in cases:
                path = Path(scratch) / label
                path.mkdir()
                for name, fixture in (("universe", universe), ("costs", entries)):
                    (path / f"{name}.json").write_text(json.dumps(fixture), encoding="utf-8")
                for solver in ADAPTERS:
                    with self.subTest(case=label, solver=solver):
                        result = measure(path, solver, path / solver, 10)
                        self.assertEqual(status, result["status"])
                        self.assertEqual(objective, result.get("objective"))
                        self.assertGreater(result["peak_rss_bytes"], 0)

if __name__ == "__main__":
    unittest.main()
