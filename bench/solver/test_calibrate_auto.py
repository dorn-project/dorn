import json
import unittest

from bench.solver.calibrate_auto import estimate


class CalibrateAutoTest(unittest.TestCase):
    def test_fresh_features_match_historical_histogram(self):
        fresh = json.loads(
            '{"binding_edges":4844,"candidates":4000,"components":[208,256,256,256,256,256,512],'
            '"edges":7375,"path_transitions":null,"seconds":0.046213107,"spread":99,"variables":2000}'
        )
        historical = dict(fresh, components={"208": 1, "256": 5, "512": 1})
        for params in (None, (0.1, 1, 2)):
            with self.subTest(params=params):
                self.assertEqual(estimate(fresh, params), estimate(historical, params))
                self.assertGreater(estimate(fresh, params), estimate(dict(fresh, components=[]), params))
                self.assertEqual(estimate(dict(fresh, components=[]), params),
                                 estimate(dict(fresh, components={}), params))
