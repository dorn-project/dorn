"""Self-check the independent exact encodings with the pinned solver environment."""

from pathlib import Path
from tempfile import TemporaryDirectory
import json
import sys
import unittest

from bench.solver.solver_baselines import ADAPTERS, add_resolvo, add_spack, measure, measure_process, summarize
from bench.solver.spack_joint import cache_entries, decode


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

    def test_spack_cache_marker_projection(self):
        version = "1.0.0"
        model = dict(roots={"lib": [version, None]}, packages={"lib": {version: {}}})
        costs = {"lib": {version: [
            dict(name="default", cost=17, c_only=True, cached_abis=["alternate_cxx"]),
            dict(name="tuned", cost=7, c_only=False, cached_abis=["incompatible_compiler"]),
        ]}}
        self.assertEqual(cache_entries(costs), [("lib-cache", version, "~tuned")])
        self.assertEqual(cache_entries({}), [])
        phases = "setup 1s\nground 30ms\nsolve 250us\n"
        root = dict(name="bench-root", dependencies=[dict(name="lib", hash="selected")])
        node = dict(name="lib", version=version, hash="selected", parameters={"tuned": False},
                    dependencies=[dict(name="lib-cache", hash="synthetic")])
        marker = dict(name="lib-cache", version=version, hash="synthetic", parameters={"tuned": False})
        def encoded(nodes):
            return phases + json.dumps({"spec": {"nodes": nodes}})
        sample = decode(encoded([root, node, marker]), model, costs, {"synthetic"})
        self.assertEqual(sample["objective"], [0, 1, 0])
        self.assertEqual((sample["spack_builds"], sample["spack_reused"]), (2, 1))
        self.assertEqual(sample["spack_phases_seconds"]["ground"], 0.03)
        empty = decode(encoded([{"name": "bench-root"}]), dict(roots={}, packages={}), {}, set())
        self.assertEqual(empty["objective"], [0, 0, 0])
        marker["parameters"]["tuned"] = True
        with self.assertRaisesRegex(ValueError, "cache marker disagrees"):
            decode(encoded([root, node, marker]), model, costs, {"synthetic"})

    def test_add_spack_retains_timeout_probe(self):
        metadata = dict(platform="linux", seed=42, repeat=5, timeout_seconds=60)
        workload = "4000 / bounded"
        exact = dict(workload=workload, solver="exact", samples=[
            dict(status="optimal", proven_optimal=True, objective=[1, 0, 2])])
        probe = dict(status="timeout", proven_optimal=False, wall_seconds=60.01, peak_rss_bytes=1024)
        spack = dict(metadata, spack_revision="test", entries=[
            dict(workload=workload, solver="spack", samples=[probe])])
        with TemporaryDirectory() as scratch:
            stem = Path(scratch) / "report"
            add_spack(dict(metadata, jobs=1, entries=[exact]), spack, stem)
            self.assertIn("0 / 1", stem.with_suffix(".md").read_text())
            rows = json.loads(stem.with_suffix(".json").read_text())["entries"]
            self.assertEqual(rows[0]["samples"], exact["samples"])
            self.assertEqual(rows[1]["samples"], [probe])


if __name__ == "__main__":
    unittest.main()
