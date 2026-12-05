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

1. Verify `cargo fmt`, `cargo clippy`, `cargo test --workspace --locked`,
   `cargo +1.85 check --workspace --locked`, and `cargo deny check`.
2. Build release archives for all five targets (`x86_64-unknown-linux-gnu`,
   `aarch64-unknown-linux-gnu`, `aarch64-apple-darwin`, `x86_64-apple-darwin`,
   `x86_64-pc-windows-msvc`) via `.github/workflows/release.yml` or native
   hosts running `./dist/build-release.sh`.
3. Generate `SHA256SUMS.txt` and build provenance attestations.
4. Replace `REPLACE_WITH_SHA256_*` placeholders in:
   - `dist/packaging/homebrew/dorn.rb`
   - `dist/packaging/scoop/dorn.json`
   - `dist/packaging/winget/dorn-project.dorn.yaml`
