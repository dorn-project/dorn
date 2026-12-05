import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import tomllib
import unittest
from unittest.mock import patch

from bench.solver import solver_bounds


class SolverBoundsTest(unittest.TestCase):
    def test_incremental_persists_fallback_seed_and_continues(self):
        with TemporaryDirectory() as tmp:
            base = Path(tmp)
            fixtures = base / "fixtures"
            for family in ("hubs", "modular"):
                work = fixtures / f"{family}-4000"
                solver_bounds.universe.dorn(work, dict(roots={}, packages={}), "x86_64-linux-gnu")
                for filename in ("universe.json", "costs.json"):
                    (work / filename).write_text("{}")
            output = base / "output"
            argv = ["solver_bounds", "joint_bench", str(fixtures), str(output), "--stage", "incremental"]
            fallback = {"status": "fallback", "objective": [42, 1, 0]}
            with patch("sys.argv", argv), patch("sys.platform", "linux"), \
                    patch.object(solver_bounds, "FAMILIES", ("hubs", "modular")), \
                    patch.object(solver_bounds, "rust_trial", side_effect=lambda *args: fallback.copy()) as trial, \
                    patch("builtins.print"):
                solver_bounds.main()
            self.assertEqual(trial.call_count, 2)
            rows = json.loads((output / "incremental.json").read_text())
            self.assertEqual([(row["family"], row["mode"], row["status"]) for row in rows],
                             [("hubs", "seed", "fallback"), ("modular", "seed", "fallback")])

    def test_neighborhood_workers_receive_absolute_fixture_paths(self):
        with TemporaryDirectory() as tmp:
            base = Path(tmp)
            fixtures = base / "fixtures"
            work = fixtures / "hubs-4000"
            work.mkdir(parents=True)
            for filename in ("universe.json", "costs.json"):
                (work / filename).write_text("{}")
            argv = ["solver_bounds", "joint_bench", os.path.relpath(fixtures), str(base / "output"),
                    "--stage", "neighborhoods"]
            with patch("sys.argv", argv), patch("sys.platform", "linux"), \
                    patch.object(solver_bounds, "FAMILIES", ("hubs",)), \
                    patch.object(solver_bounds, "rust_trial", side_effect=lambda *args: {}) as trial, \
                    patch.object(solver_bounds, "measure", side_effect=lambda *args: {}) as worker, \
                    patch("builtins.print"):
                solver_bounds.main()
            self.assertEqual(worker.call_count, 9)
            self.assertTrue(all(call.args[0] == work.resolve() for call in worker.call_args_list))
            self.assertEqual([call.args[-2:] for call in trial.call_args_list],
                             [("hybrid", 5), ("guided", 5), ("guided", 5),
                              ("hybrid", 5), ("hybrid", 5), ("guided", 5)])

    def test_incremental_preserves_arm64_fixture_target(self):
        with TemporaryDirectory() as tmp:
            base = Path(tmp)
            work = base / "fixtures" / "hubs-4000"
            model = dict(roots={"demo": ["1.0.0", None]}, packages={"demo": {"1.0.0": {}}})
            target = "aarch64-linux-gnu"
            solver_bounds.universe.dorn(work, model, target)
            (work / "universe.json").write_text(json.dumps(model))
            (work / "costs.json").write_text("{}")
            lock = f"targets = ['{target}']\n[[package]]\nname = 'demo'\nversion = '1.0.0'\n"

            def trial(_, fixture, dest, model, costs, mode, budget):
                if dest.name == "hubs-previous":
                    dest.mkdir(parents=True)
                    (dest / "events").write_text("fallback []\n0\n{}\n" + lock)
                else:
                    edited_targets = tomllib.loads((fixture / "dorn.toml").read_text())["package"]["targets"]
                    previous_targets = tomllib.loads((fixture / "previous.lock").read_text())["targets"]
                    self.assertEqual(edited_targets, previous_targets)
                return {"status": "feasible"}

            with patch.object(solver_bounds, "FAMILIES", ("hubs",)), \
                    patch.object(solver_bounds, "rust_trial", side_effect=trial), patch("builtins.print"):
                rows = solver_bounds.incremental(base / "joint_bench", work.parent, base / "out")
            self.assertEqual(len(rows), 12)
