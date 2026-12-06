"""Independent encodings of the joint benchmark's mandatory package model."""

def version_key(version):
    return tuple(map(int, version.split(".")))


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


ADAPTERS = {"clingo": clingo, "rc2": maxsat}
