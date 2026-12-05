# Release packaging and installation

This directory holds release-build scripts and package-manager manifest
templates for Dorn.

## Local release build (Linux / macOS)

Build a deterministic release tarball, generate `SHA256SUMS.txt`, and run a
smoke test on the extracted binary:

```sh
./dist/build-release.sh
```

Options:

- `--target <triple>`: target triple (defaults to host `rustc -vV` target)
- `--version <semver>`: override version label (defaults to `Cargo.toml`)
- `--out-dir <dir>`: output directory (defaults to `target/dist`)
- `DORN_SIGN_CMD`: optional signing command invoked on the produced archive

## Testing the shell installer locally

After running `./dist/build-release.sh`, verify `install.sh` offline against
the local `target/dist` directory:

```sh
sh install.sh --version <version> --from-dir target/dist --prefix /tmp/dorn-test
/tmp/dorn-test/bin/dorn --version
```

## Release checklist (for maintainers)

### 1. Registry signing key rotation (`dorn-project/registry`)

1. Publish a snapshot of `dorn-project/registry` signed by the production
   Ed25519 key (and, during a live rotation, by both the old and new keys for
   the overlap window).
2. Verify the published checkout with `dorn-index verify` against the
   production public pin.
3. Update `DORN_PROJECT_REGISTRY_KEYS` in `crates/dorn-manifest/src/lib.rs`
   from the staging key to the production pin (removing the staging key once
   the cutover is complete), and update `docs/registries.md` / `README.md` to
   remove the staging-key note.
4. Run `dorn lock` against `https://github.com/dorn-project/registry.git` and
   verify offline replay (`dorn lock --offline --locked`).

### 2. Pre-release validation

1. Run native checks:
   - `cargo fmt --all --check`
   - `cargo clippy --workspace --all-targets -- -D warnings`
   - `cargo test --workspace --locked`
   - `cargo +1.85 check --workspace --locked`
   - `cargo deny check`
2. Verify `examples/offline`, `examples/c-recipe`, and `examples/git-registry`.

### 3. Version bump, changelog, and tagging

1. Confirm `[workspace.package].version` and internal `[workspace.dependencies]`
   versions in `Cargo.toml` match the target release version (`<version>`).
2. Move `## [Unreleased]` entries in `CHANGELOG.md` under
   `## [<version>] — YYYY-MM-DD`.
3. Merge the release-prep PR to `main`, then create and push the release tag:
   ```sh
   git tag -a "v<version>" -m "dorn v<version>"
   git push origin "v<version>"
   ```

### 4. Release archives, checksums, and installers

1. Build release archives for all five targets (`x86_64-unknown-linux-gnu`,
   `aarch64-unknown-linux-gnu`, `aarch64-apple-darwin`, `x86_64-apple-darwin`,
   `x86_64-pc-windows-msvc`) via `.github/workflows/release.yml` or native
   hosts running `./dist/build-release.sh`.
2. Generate `SHA256SUMS.txt` and build provenance attestations, and publish the
   GitHub Release after verifying checksums and `install.sh` / `install.ps1`.
3. Replace `REPLACE_WITH_SHA256_*` placeholders in:
   - `dist/packaging/homebrew/dorn.rb`
   - `dist/packaging/scoop/dorn.json`
   - `dist/packaging/winget/dorn-project.dorn.yaml`

### 5. crates.io publishing order

1. Remove `publish = false` from `[workspace.package]` in `Cargo.toml` (only
   after coordinator approval for crates.io publication).
2. Dry-run packaging (`cargo package --locked -p <crate>`) and publish in
   workspace dependency order (wait for each wave to appear in the crates.io
   index before starting the next):
   - **Wave 1:** `dorn-core`
   - **Wave 2:** `dorn-abi`, `dorn-cas`, `dorn-lockfile`, `dorn-manifest`, `dorn-recipe`
   - **Wave 3:** `dorn-index`, `dorn-toolchain`
   - **Wave 4:** `dorn-import`, `dorn-registry`
   - **Wave 5:** `dorn-cache`, `dorn-migrate`, `dorn-resolver`
   - **Wave 6:** `dorn-install`, `dorn-planner`
   - **Wave 7:** `dorn-build`
   - **Wave 8:** `dorn-cli`
