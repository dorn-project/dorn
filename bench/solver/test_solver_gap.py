"""Structural and scoring checks for the equal-budget fixtures."""

from collections import Counter
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from bench.compare.check import validate
from bench.solver.exact_adapters import Problem
from bench.solver.joint import generate_costs
from bench.solver.real_universe import extract, project, recipe
from bench.solver.solver_gap import reference, rust_trial
from bench.solver.universe import FAMILIES, structured


class SolverGapTest(unittest.TestCase):
    @patch("bench.solver.solver_gap.score", return_value=(2, 0, 0))
    @patch("bench.solver.solver_gap.measure_process", return_value=(137, 5, 1024))
    def test_guided_runs_with_budget_and_retains_the_fallback(self, measure, score):
        with TemporaryDirectory() as scratch:
            output = Path(scratch)
            (output / "events").write_text('fallback "seed"\n')
            row = rust_trial("joint_bench", output, output, {}, {}, "guided", 5)
            measure.assert_called_once_with(["joint_bench", "guided", "5"], output, 5,
                                            cwd=output, finish_baseline=True)
            self.assertEqual(row["status"], "fallback")
            score.assert_called_once_with({}, {}, {}, "seed", True)

    @patch("bench.solver.solver_gap.score", return_value=(2, 0, 0))
    @patch("bench.solver.solver_gap.measure_process")
    def test_refinement_checkpoint_requires_a_complete_event(self, measure, score):
        with TemporaryDirectory() as scratch:
            output = Path(scratch)
            measure.return_value = (137, 5, 1024)
            for suffix, expected in (
                ('incumbent [{"a":"default"},"blocker"]\nproof exact\n', "feasible"),
                ('incumbent [{"a":"default"},"blocker"]', "fallback"),
                ("", "fallback"),
            ):
                with self.subTest(suffix=suffix):
                    (output / "events").write_text('fallback "seed"\n' + suffix)
                    row = rust_trial("unused", output, output, {}, {}, "auto", 5)
                    self.assertEqual(row["status"], expected)
                    self.assertFalse(row["proven_optimal"])
                    self.assertEqual(score.call_args.args[3], "blocker" if suffix.endswith("\n") else "seed")

    def test_structured_graphs_are_seeded_and_have_a_mandatory_witness(self):
        for family in FAMILIES:
            with self.subTest(family=family):
                graph = structured(family, 260, 42)
                self.assertEqual(graph, structured(family, 260, 42))
                self.assertNotEqual(graph["packages"], structured(family, 260, 43)["packages"])
                chosen = dict.fromkeys(graph["packages"], "1.0.0")
                self.assertEqual(validate(graph, chosen)["packages"], 260)
                Problem(graph, generate_costs(graph, 42, family))
        with self.assertRaises(ValueError):
            structured("chain", 0, 42)

    def test_recipe_is_static_and_projects_literal_ranges(self):
        audit = Counter()
        records = recipe(b"""
class Demo(Package):
    version("1.0", checksum())
    version("2.0", checksum())
    depends_on("lib@1:2", when="@2:")
    depends_on("ignored", when="+feature")
    depends_on(create_string())
""", 8, audit)
        self.assertEqual(records, [("1.0", []), ("2.0", [("lib", "1:2")])])
        result = project({"demo": records, "lib": [("1.0", []), ("2.0", []),
                                                   ("3.0", [("demo", None)])]}, "spack", audit)
        self.assertEqual(result["demo"]["2.0.0"], {"lib": ["1.0.0", "2.0.0"]})
        self.assertEqual(result["lib"]["3.0.0"], {})
        self.assertEqual(audit, dict(complex_selector_omitted=2, cycle_edge_omitted=1))

    @patch("bench.solver.real_universe.vcpkg",
           return_value={"3fd": [("1", [("lib", None)])], "lib": [("1", [])]})
    @patch("bench.solver.real_universe.Checkout")
    def test_extraction_maps_native_names_in_packages_roots_and_dependencies(self, checkout, _):
        checkout.return_value.inputs = {}
        model = extract("unused", "vcpkg", 2)
        self.assertEqual(set(model["roots"]), {"port-3fd", "port-lib"})
        self.assertEqual(model["packages"]["port-3fd"]["1.0.0"], {"port-lib": ["1.0.0", None]})

    def test_references_label_bounds_and_reject_conflicting_proofs(self):
        graph = structured("chain", 1, 42)
        problem = Problem(graph, generate_costs(graph, 42, "chain"))
        bound = min(problem.coeffs[v] for v in problem.groups[0])
        self.assertEqual(reference(problem, []), ("lower bound", bound))
        rows = [dict(proven_optimal=True, objective=bound)]
        self.assertEqual(reference(problem, rows), ("proven optimum", bound))
        with self.assertRaisesRegex(ValueError, "inconsistent optimum"):
            reference(problem, rows + [dict(proven_optimal=True, objective=(bound[0] + 1, 0, 0))])

    def test_miss_only_certificate_is_not_a_lexicographic_proof(self):
        graph = structured("chain", 1, 42)
        problem = Problem(graph, generate_costs(graph, 42, "chain"))
        certified = min(problem.coeffs[v][0] for v in problem.groups[0]) + 1
        rows = [dict(proven_optimal=False, proven_miss_optimal=True,
                     certified_miss_bound=certified, objective=(certified, 2, 3))]
        self.assertEqual(reference(problem, rows), ("lower bound", (certified, 0, 0)))


if __name__ == "__main__":
    unittest.main()
