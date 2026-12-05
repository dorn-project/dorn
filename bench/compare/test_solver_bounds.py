import os
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import solver_bounds


class SolverBoundsTest(unittest.TestCase):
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
                    patch.object(solver_bounds, "rust_trial", side_effect=lambda *args: {}), \
                    patch.object(solver_bounds, "measure", side_effect=lambda *args: {}) as worker, \
                    patch("builtins.print"):
                solver_bounds.main()
            self.assertEqual(worker.call_count, 9)
            self.assertTrue(all(call.args[0] == work for call in worker.call_args_list))
