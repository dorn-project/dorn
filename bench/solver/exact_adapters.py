"""Independent encodings of the joint benchmark's mandatory package model."""

from math import ceil
from pathlib import Path
import time

from bench.solver.verify_exact import version_key


class Problem:
    def __init__(self, universe, costs):
        packages = universe["packages"]
        required = set(universe["roots"])
        pending = list(required)
        while pending:
            versions = packages[pending.pop()]
            if not versions:
                raise ValueError("empty release set")
            common = set.intersection(*(set(deps) for deps in versions.values()))
            pending.extend(common - required)
            required.update(common)
        if required != packages.keys():
            raise ValueError("expected every package to be mandatory")

        self.coeffs = [(0, 0, 0)]
        self.groups = []
        choices = {}
        for name, versions in packages.items():
            order = sorted(versions, key=version_key, reverse=True)
            choices[name] = {v: len(self.coeffs) + i for i, v in enumerate(order)}
            self.groups.append(list(choices[name].values()))
            for rank, version in enumerate(order):
                def score(entry):
                    cached = entry["cached_abis"]
                    if "exact" in cached:
                        return (0, 0, rank)
                    if entry["c_only"] and "alternate_cxx" in cached:
                        return (0, 1, rank)
                    return (entry["cost"], 0, rank)

                self.coeffs.append(min(map(score, costs[name][version])))

        def eligible(name, bounds):
            low, high = bounds
            return [i for version, i in choices[name].items()
                    if version_key(version) >= version_key(low)
                    and (high is None or version_key(version) <= version_key(high))]

        self.clauses = [eligible(name, bounds) for name, bounds in universe["roots"].items()]
        for name, versions in packages.items():
            for version, deps in versions.items():
                for dep, bounds in deps.items():
                    self.clauses.append([-choices[name][version], *eligible(dep, bounds)])
        self.distance_base = 1 + sum(len(group) - 1 for group in self.groups)
        self.cost_base = self.distance_base * (len(self.groups) + 1)
        self.weights = [self.weight(score) for score in self.coeffs]

    def weight(self, score):
        cost, relaxed, distance = score
        return cost * self.cost_base + relaxed * self.distance_base + distance

    def value(self, selected):
        if any(sum(v in selected for v in group) != 1 for group in self.groups):
            raise ValueError("solver model violates a package choice")
        if any(not any((abs(lit) in selected) == (lit > 0) for lit in clause) for clause in self.clauses):
            raise ValueError("solver model violates a dependency")
        return tuple(sum(self.coeffs[v][i] for v in selected) for i in range(3))


def clingo(problem, trial, strategy="usc,one"):
    import clingo as asp

    solver = asp.Control(["--parallel-mode=1", f"--opt-strategy={strategy}"])

    def term(literal):
        return f"x({literal})" if literal > 0 else f"not x({-literal})"

    rules = ["1 {" + ";".join(map(term, group)) + "} 1." for group in problem.groups]
    rules.extend(":- " + ",".join(term(-lit) for lit in clause) + "." if clause else ":-."
                 for clause in problem.clauses)
    for i in range(3):
        rules.append("#minimize {" + ";".join(
            [f"0@{3-i}"] + [f"{cost[i]}@{3-i},{k}:x({k})"
                            for k, cost in enumerate(problem.coeffs) if cost[i]]
        ) + "}.")
    program = "\n".join(rules)
    solver.add("base", [], program)
    solver.ground([("base", [])])
    trial.encoded("symbolic atoms / source rules", len(solver.symbolic_atoms), len(rules), len(program))

    def on_model(model):
        trial.model({symbol.arguments[0].number for symbol in model.symbols(atoms=True)})

    with solver.solve(async_=True, on_model=on_model) as handle:
        if not handle.wait(trial.remaining()):
            handle.cancel()
        result = handle.get()
    if result.interrupted:
        lower = solver.statistics["summary"]["lower"]
        trial.bound("lexicographic", [int(value) for value in lower], final=True)
        return "timeout"
    return "optimal" if result.satisfiable and result.exhausted else "infeasible"


def clingo_bb(problem, trial):
    return clingo(problem, trial, "bb")


def maxsat(problem, trial):
    from itertools import combinations
    from pysat.examples.rc2 import RC2
    from pysat.formula import WCNF

    class MeasuredRC2(RC2):
        def process_core(self):
            super().process_core()
            trial.bound("weighted", self.cost)

    formula = WCNF()
    for group in problem.groups:
        formula.append(group)
        for a, b in combinations(group, 2):
            formula.append([-a, -b])
    for clause in problem.clauses:
        formula.append(clause)
    for v, weight in enumerate(problem.weights):
        if weight:
            formula.append([-v], weight=weight)
    with MeasuredRC2(formula, solver="g3") as solver:
        trial.encoded("variables / hard + soft clauses", formula.nv, len(formula.hard) + len(formula.soft))
        model = solver.compute()
        if model is None:
            return "infeasible"
        trial.model({v for v in model if 0 < v < len(problem.coeffs)})
        trial.bound("weighted", solver.cost, final=True)
        return "optimal"


def pseudo_boolean(problem, trial):
    from exact import Exact

    def terms(coefficients):
        return " ".join(f"{coef:+d} x{v}" for v, coef in coefficients if coef)

    def clause_row(clause):
        return (terms((abs(lit), 1 if lit > 0 else -1) for lit in clause),
                f">= {1 - sum(lit < 0 for lit in clause)}")

    rows = [(terms((v, 1) for v in group), "= 1") for group in problem.groups]
    rows.extend(clause_row(clause) for clause in problem.clauses)
    header = f"* #variable= {len(problem.coeffs)-1} #constraint= {len(rows)}\n"
    objective = terms(enumerate(problem.weights))
    path = Path("model.opb")
    path.write_text(header + f"min: {objective} ;\n" +
                    "".join(f"{row} {bound} ;\n" for row, bound in rows), encoding="ascii")

    def read_terms(tokens):
        return [(int(coef), var) for coef, var in zip(tokens[::2], tokens[1::2], strict=True)]

    solver = Exact()
    names = [f"x{i}" for i in range(1, len(problem.coeffs))]
    for v in names:
        solver.addVariable(v)
    with path.open(encoding="ascii") as stream:
        next(stream)
        solver.setObjective(read_terms(next(stream).split()[1:-1]))
        for line in stream:
            *body, relation, rhs, _ = line.split()
            solver.addConstraint(read_terms(body), True, int(rhs), relation == "=", int(rhs))
    trial.encoded("variables / OPB rows", len(names), len(rows), path.stat().st_size)

    def record(first):
        trial.model({i for i, value in enumerate(solver.getLastSolutionFor(names), 1) if value},
                    first=first)

    status = solver.runOnce(timeout=max(0.001, trial.remaining()))
    if status == "SAT":
        record(first=True)
        status = solver.runFull(optimize=True, timeout=max(0.001, trial.remaining()))
    if solver.hasSolution() or status == "TIMEOUT":
        trial.bound("weighted", solver.getDualBound(), final=True)
        if solver.hasSolution():
            record(first=False)
    if status == "UNSAT":
        return "optimal" if solver.hasSolution() else "infeasible"
    if status == "SAT":
        return "optimal"
    if status == "TIMEOUT":
        return "timeout"
    raise ValueError(f"unexpected Exact status: {status}")


def smt(problem, trial):
    import z3

    solver = z3.Optimize()
    x = [None] + [z3.Bool(f"x{i}") for i in range(1, len(problem.coeffs))]
    for group in problem.groups:
        solver.add(z3.PbEq([(x[v], 1) for v in group], 1))
    for clause in problem.clauses:
        solver.add(z3.Or(*(x[lit] if lit > 0 else z3.Not(x[-lit]) for lit in clause)))
    objectives = [solver.minimize(z3.Sum([z3.IntVal(0)] +
                                        [z3.If(x[v], c[i], 0)
                                         for v, c in enumerate(problem.coeffs) if c[i]]))
                  for i in range(3)]
    trial.encoded("Boolean variables / assertions", len(x)-1, len(problem.groups) + len(problem.clauses))

    def report(model):
        try:
            selected = {i for i, var in enumerate(x[1:], 1)
                        if z3.is_true(model.evaluate(var, model_completion=True))}
        except z3.Z3Exception as exc:
            if str(exc) not in ("b'canceled'", "canceled"):
                raise
        else:
            trial.model(selected)

    solver.set_on_model(report)
    solver.set(timeout=max(1, int(trial.remaining() * 1000)), priority="lex")
    try:
        result = solver.check()
    except z3.Z3Exception as exc:
        if str(exc) not in ("b'canceled'", "canceled"):
            raise
        result = z3.unknown
    if result == z3.sat:
        report(solver.model())
        return "optimal"
    if result == z3.unsat:
        return "infeasible"
    lower = objectives[0].lower()
    if z3.is_int_value(lower):
        trial.bound("compile_cost", lower.as_long(), final=True)
    return "timeout"


def cp_sat(problem, trial):
    from ortools.sat.python import cp_model

    model = cp_model.CpModel()
    x = [None] + [model.new_bool_var(f"x{i}") for i in range(1, len(problem.coeffs))]
    for group in problem.groups:
        model.add_exactly_one(x[i] for i in group)
    for clause in problem.clauses:
        model.add_bool_or(x[lit] if lit > 0 else ~x[-lit] for lit in clause)
    model.minimize(sum(w * x[i] for i, w in enumerate(problem.weights) if w))
    solver = cp_model.CpSolver()
    solver.parameters.num_search_workers = 1
    trial.encoded("Boolean variables / constraints", len(x)-1, len(model.proto.constraints),
                  model.proto.ByteSize())
    solver.parameters.max_time_in_seconds = trial.remaining()

    class Incumbent(cp_model.CpSolverSolutionCallback):
        def on_solution_callback(self):
            trial.model({i for i, var in enumerate(x[1:], 1) if self.boolean_value(var)})

    status = solver.solve(model, Incumbent())
    if status != cp_model.INFEASIBLE:
        trial.bound("weighted", ceil(solver.best_objective_bound - 1e-6), final=True)
    return {cp_model.OPTIMAL: "optimal", cp_model.INFEASIBLE: "infeasible",
            cp_model.FEASIBLE: "timeout", cp_model.UNKNOWN: "timeout"}[status]


ADAPTERS = {"clingo": clingo, "clingo-bb": clingo_bb, "rc2": maxsat, "pb-exact": pseudo_boolean,
            "z3": smt, "cp-sat": cp_sat}
