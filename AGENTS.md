# Working on Boba

## Layout and checks

- `crates/boba-*`: one subsystem per crate. CLI commands live under
  `crates/boba-cli/src/commands/`; CLI and cross-crate integration tests are under
  `crates/boba-cli/tests/`. Unit tests live with their code.
- Criterion benchmarks live in `crates/boba-cas/benches/cas.rs` and
  `crates/boba-build/benches/graph.rs`.
- [ARCHITECTURE.md](ARCHITECTURE.md) owns contracts and accepted decisions.
  [ROADMAP.md](ROADMAP.md) owns work items and prerequisites. CI lives in
  `.github/workflows/ci.yml`.
- This repo uses SHA-256 object IDs. `actions/checkout` does not support them, so CI checks out manually.

From the workspace root (Rust stable except for the explicit MSRV check):

```sh
cargo build --workspace --locked
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo +1.85 check --workspace --locked
cargo bench --workspace --no-run --locked
cargo bench --workspace --locked
```

The no-run benchmark command is the CI compile check; the last command measures the
benchmarks. Use Rust 1.85 as the minimum supported version and keep `Cargo.lock` committed.

## Parallel ownership

1. Pick an unchecked ROADMAP ID whose prerequisites are done. Claim it in the work
   tracker or coordination channel and name the crate(s), tests, and platform(s) you own.
   Only one agent should edit a crate at a time unless file boundaries are agreed first.
2. Check callers and the direct dependency DAG before editing. Keep policy in its owning
   crate and wire public contracts at the CLI boundary. Coordinate interface changes with
   dependent-crate owners before editing.
3. For public `boba-core` type changes or changes to a canonical encoding, update
   ARCHITECTURE.md and bump the schema version line of each affected encoding
   (`abi-v1` or `buildkey-v1` today). For lockfile format changes, update its format
   version and compatibility tests.
4. Mark the ROADMAP checkbox only after the behavior and checks are complete; record
   unverified platforms explicitly. Split unrelated work rather than absorbing its scope.

## Rules

- Model Windows, Linux, and macOS on x86-64 and ARM64. Keep public types platform-neutral;
  gate behavior, not types. Use `std::path` for native paths, `Target::host()` for host
  triple detection, and pass compilation targets explicitly.
- No unsafe Rust or panics in library code. Return crate-local errors and keep scaffolds
  returning `Unimplemented` until their behavior is implemented.
- Add external dependencies under `[workspace.dependencies]` first, then inherit them in
  crate manifests. Respect the existing DAG and MSRV.
- Write tests for implemented behaviors, including empty and error cases where applicable.
  Keep serialized output and tie-breaking deterministic. Test platform-neutral logic with
  explicit target data; report native platform checks separately.
- Use Conventional Commits (e.g. `feat: add local binary cache lookup`). Keep commits
  focused on the claimed roadmap item.

**Done:** formatting, Clippy with warnings denied, workspace tests, and the locked MSRV
check pass; benchmark targets compile if touched; affected docs and roadmap status match
the implementation.
