"""Self-check the independent exact encodings with the pinned solver environment."""

from pathlib import Path
from tempfile import TemporaryDirectory
import json
import unittest

from solver_baselines import ADAPTERS, add_resolvo, measure, summarize


class BaselinesTest(unittest.TestCase):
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

    def test_cross_check_rejects_disagreement(self):
        report = dict(entries=[], repeat=1, jobs=1, timeout_seconds=60)
        entries = {"a": [dict(proven_optimal=True, objective=[1, 0, 0])],
                   "b": [dict(proven_optimal=True, objective=[0, 0, 0])]}
        with self.assertRaisesRegex(ValueError, "inconsistent optimum"):
            summarize(report, {"test": entries})

    def test_add_resolvo_preserves_proofs(self):
        metadata = dict(platform="linux", seed=42, repeat=1, timeout_seconds=60)
        exact = dict(workload="test", solver="exact", samples=[
            dict(status="optimal", proven_optimal=True, objective=[1, 0, 2])])
        resolvo = dict(workload="test", solver="resolvo", timeouts=0, samples=[
            dict(seconds=0.1, objective=[2, 0, 0])])
        with TemporaryDirectory() as scratch:
            stem = Path(scratch) / "report"
            report = dict(metadata, jobs=1, entries=[exact])
            with self.assertRaisesRegex(ValueError, "missing Resolvo workloads"):
                add_resolvo(report, dict(metadata, entries=[]), stem)
            add_resolvo(report, dict(metadata, entries=[resolvo]), stem)
            exact_row, resolvo_row = json.loads(stem.with_suffix(".json").read_text())["entries"]
            self.assertEqual(exact_row["samples"], exact["samples"])
            self.assertEqual(resolvo_row["gap"], [1, 0, -2])
            self.assertFalse(resolvo_row["samples"][0]["proven_optimal"])


if __name__ == "__main__":
    unittest.main()
