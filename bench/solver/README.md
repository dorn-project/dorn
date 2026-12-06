# Solver benchmarks

See the [benchmark setup](../README.md#reproduce) for the equal-budget comparison
and the [final report](../results/solver/2026-12-05-linux-x86_64-solver-final.md)
for results and proof provenance.

For a longer proof check on the modular 4,000-package fixture, use the inputs
serialized by `solver_gap`:

```sh
python -B -m bench.solver.solver_baselines \
  "$HOME/dorn-gap-trials/modular-4000" --worker clingo --timeout 600
```
