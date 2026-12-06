# Working on Dorn

Follow [CONTRIBUTING.md](CONTRIBUTING.md) for crate ownership, engineering and
encoding rules, and validation. [ARCHITECTURE.md](ARCHITECTURE.md) defines the
contracts.

## Parallel ownership

1. Check callers and the direct dependency DAG before editing. Keep policy in its owning
   crate and wire public contracts at the CLI boundary. Coordinate interface changes with
   dependent-crate owners before editing.
