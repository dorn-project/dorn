# Release packaging

The [Release workflow](../.github/workflows/release.yml) builds native x64 and
ARM64 archives on Linux, macOS, and Windows. A manual run or a packaging pull
request builds the same matrix, tests each archive with its platform installer,
and uploads a `release-bundle` artifact without publishing or attesting anything.
Linux builds target glibc 2.35 or older.

## Local archives

Run `./dist/build-release.sh` on Linux or macOS to build and smoke-test the host
archive in `target/dist`. The optional `--target`, `--version`, and `--out-dir`
flags select the target, confirm the workspace version, and override the output
directory. On Windows, `dist/build-release.ps1` accepts a native Windows target
triple as `-Target` and uses the same output directory by default.

To test without reaching GitHub, point the platform installer at the local
archive directory and supply the workspace version and a scratch prefix.

## Publishing

After the release is authorized, push an annotated tag matching the workspace
version (for example, `v0.1.0`). The workflow creates a **draft** GitHub Release
with the archives, both installers, `SHA256SUMS.txt`, provenance attestations,
and Homebrew, Scoop, and WinGet manifests rendered from the actual archive
hashes. Verify the draft assets and provenance before making the release public.
The latest-release installer URLs become usable only after publication.

After publishing, download `dorn.rb` and `SHA256SUMS.txt` from the tagged
release. Verify the formula against its checksum, replace `Formula/dorn.rb`
in [dorn-project/homebrew-tap](https://github.com/dorn-project/homebrew-tap),
and merge the update through a PR after the tap's audit and install checks
pass. Users can then install with `brew install dorn-project/tap/dorn`.

The Scoop manifest can be installed by URL or distributed via a bucket, and the
WinGet manifest is ready for submission to the WinGet community repository.
Generating these files does not list Dorn in any package-manager index.

### crates.io publishing order

Package the publishable workspace crates together to validate unpublished
dependencies. For a real publication, publish in dependency order and wait for
each wave to appear in the crates.io index before starting the next:

1. `dorn-core`
2. `dorn-abi`, `dorn-cas`, `dorn-lockfile`, `dorn-manifest`, `dorn-recipe`
3. `dorn-cache`, `dorn-index`, `dorn-toolchain`
4. `dorn-install`, `dorn-planner`, `dorn-registry`
5. `dorn-build`, `dorn-migrate`, `dorn-resolver`
6. `dorn-cli` (installs the `dorn` executable)

`dorn-import` is a maintainer tool and is not required for the published CLI.
