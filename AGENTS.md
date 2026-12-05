# Working on Dorn

Follow [CONTRIBUTING.md](CONTRIBUTING.md) for crate ownership, engineering and
encoding rules, and validation. [ARCHITECTURE.md](ARCHITECTURE.md) defines the
contracts; [ROADMAP.md](ROADMAP.md) tracks prerequisites and work items.

## Parallel ownership

1. Pick an unchecked ROADMAP ID whose prerequisites are done. Claim it in the work
   tracker or coordination channel and name the crate(s), tests, and platform(s) you own.
   Only one agent should edit a crate at a time unless file boundaries are agreed first.
2. Check callers and the direct dependency DAG before editing. Keep policy in its owning
   crate and wire public contracts at the CLI boundary. Coordinate interface changes with
   dependent-crate owners before editing.
3. Mark the ROADMAP checkbox only after the behavior and checks are complete; record
   unverified platforms explicitly. Split unrelated work rather than absorbing its scope.
