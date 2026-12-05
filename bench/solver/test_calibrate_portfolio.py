import unittest

from bench.solver.calibrate_portfolio import compare, dispatch, fit


class PortfolioTests(unittest.TestCase):
    def test_training_keeps_quality_win_without_more_fallbacks(self):
        rows = [("large-4000", 30, 1.2, "core", {
            "core": [{"status": "feasible", "objective": [9, 0, 0]}],
            "lp": [{"status": "miss-optimal", "objective": [8, 1, 0]}],
        })]
        self.assertEqual(dispatch(rows[0], fit(rows)), "lp")
        self.assertEqual(compare(rows, fit(rows)), (0, 1, 0))

    def test_training_rejects_more_fallbacks(self):
        rows = [("small-1000", 5, 0.3, "core", {
            "core": [{"status": "feasible", "objective": [9, 0, 0]}],
            "lp": [{"status": "fallback", "objective": [8, 1, 0]}],
        })]
        self.assertEqual(dispatch(rows[0], fit(rows)), "core")

    def test_empty_training_disables_lp(self):
        self.assertEqual(dispatch(("test-1", 30, 2.0, "core", {}), fit([])), "core")
