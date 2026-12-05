# Contributing to Dorn

## Development setup

Install stable Rust and the MSRV toolchain with rustup. Add rustfmt and Clippy to
stable:

```sh
rustup toolchain install stable 1.85
rustup component add rustfmt clippy --toolchain stable
```

Install a native C/C++ toolchain (GCC or Clang on Linux, Visual Studio Build
Tools with the C++ workload and SDK on Windows, Xcode Command Line Tools on
macOS). Install CMake, Meson, or other package-specific build tools for the
fixtures you run. See [the README](README.md#platform-support) for native evidence.

## Layout and checks

- `crates/dorn-*`: one subsystem per crate. CLI commands live under
  `crates/dorn-cli/src/commands/`; CLI and cross-crate integration tests are under
  `crates/dorn-cli/tests/`. Unit tests live with their code.
- Criterion benchmarks live in `crates/dorn-cas/benches/cas.rs` and
  `crates/dorn-build/benches/graph.rs`.
- [Benchmark methodology and reproduction](bench/README.md) covers package-manager
  comparisons, solver research and their result archives.
- [ARCHITECTURE.md](ARCHITECTURE.md) owns contracts and accepted decisions.
  [ROADMAP.md](ROADMAP.md) owns work items and prerequisites. CI lives in
  `.github/workflows/ci.yml`.
- This repo uses SHA-256 object IDs. `actions/checkout` does not support them, so CI checks out manually.

### Done checks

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

The no-run benchmark command compiles targets; the last command measures them.
Run the same Cargo commands on Ubuntu, Windows, and macOS with native toolchains.
Use Rust 1.85 as the minimum supported version and keep `Cargo.lock` committed.
Run the ignored integration suites on the relevant native platforms and report
host OS, architecture, compiler, and any skipped cases separately. Cross-builds and
cross-platform unit fixtures do not count as native verification.

```sh
cargo test -p dorn-cli --test e2e -- --ignored
cargo test -p dorn-cli --test phase3 -- --ignored
```

The networked build/cache fixtures need curl, CMake, and a native C/C++ toolchain.
Some also require Meson, Ninja, Make, or bubblewrap. See the [benchmark hub](bench/README.md)
for the Python benchmark suite's setup and test command.

**Done:** formatting, Clippy with warnings denied, workspace tests, and the locked MSRV
check pass; benchmark targets compile if touched; affected docs and roadmap status match
the implementation.

## Crate ownership

| Crates | Own |
| --- | --- |
| `dorn-core` | Identities, targets, cfg, digests |
| `dorn-manifest`, `dorn-lockfile`, `dorn-recipe` | Project inputs, resolved graphs, and declarative recipe inputs, respectively |
| `dorn-registry`, `dorn-resolver`, `dorn-planner` | Source adapters, version selection, and build/fetch planning, respectively |
| `dorn-migrate` | Static Conan/vcpkg imports and upstream checksum verification; never execute foreign recipes |
| `dorn-toolchain`, `dorn-abi` | Toolchain discovery and ABI derivation; ABI encoding and compatibility, respectively |
| `dorn-build`, `dorn-install` | Source staging and build execution; user-prefix materialization, respectively |
| `dorn-cache`, `dorn-cas` | Build keys, artifact capture and indexes; immutable blob storage, respectively |
| `dorn-cli` | Dispatch, lock/fetch/build/install orchestration, and reporting |

## Changes and encoding versions

Update [ARCHITECTURE.md](ARCHITECTURE.md) for public `dorn-core` type changes and
encoding changes. Changing an encoding requires bumping its version and updating
compatibility tests and examples. Current versions: ABI `abi-v1`, build key
`dorn-buildkey-v1`, lockfile v1, recipe v1, artifact manifest v1, registry index v1.

## Engineering rules

- Model Windows, Linux, and macOS on x86-64 and ARM64. Keep public types platform-neutral;
  gate behavior, not types. Use `std::path` for native paths, `Target::host()` for host
  triple detection, and pass compilation targets explicitly.
- No unsafe Rust or panics in library code. Return crate-local errors and keep scaffolds
  returning `Unimplemented(&'static str)` until their behavior is implemented.
- Add external dependencies under `[workspace.dependencies]` first, then inherit them in
  crate manifests. Respect the existing DAG and MSRV.
- Write tests for implemented behaviors, including empty and error cases where applicable.
- Trust registry signing keys only when pinned in the manifest, not when advertised by
  the registry. Keep resolved features target-specific, separate from cfg evaluation.
- Remote cache imports require a pinned key signature binding the digest to the build
  key. ABI relaxation never changes the producer key or drops source, options or
  dependency keys from candidate matching.
  Keep serialized output and tie-breaking deterministic. Test platform-neutral logic with
  explicit target data. Gate native-only tests and implementations with `#[cfg(...)]`
  on behavior, not shared types; report native platform checks separately.
- The workspace is MIT OR Apache-2.0. Per-file license headers are not required.
- Keep local-registry test fixtures offline and check both lock determinism and CAS
  digest failures when changing resolver or registry behavior.
- Test sparse HTTP behavior with a loopback listener. Recipe steps use bubblewrap on
  Linux; require explicit opt-in if unavailable. Never fall back after a sandbox failure.
  Keep the CLI command list in ARCHITECTURE.md aligned with `dorn --help`.
- Keep CAS publication and removal in `dorn-cas`. CLI operations that use or publish
  cache references must hold the shared CAS GC lock; the collector holds it exclusively.
- Keep joint resolution and planning orchestration in the CLI; planners accept
  candidate locks and do not depend on the resolver.
- Local publication must refuse duplicate versions and must re-sign a signed index.
  The SBOM reads provenance from the lock; it must not query mutable registry metadata.
- Cross builds derive runtime from target headers and never invoke a target test or emulator.
- Use Conventional Commits (e.g. `feat: add local binary cache lookup`). Keep commits
  focused on the claimed roadmap item.
