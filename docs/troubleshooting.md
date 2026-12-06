---
title: Troubleshooting
description: Find fixes for installation, toolchain, lockfile, integrity, sandbox, and binary cache problems.
---

# Troubleshooting

Match the first line of your diagnostic to the examples on this page. Paths,
target names, and digests in the examples vary.

## Installation and PATH

```text
dorn: command not found
```

Your shell can't find the Dorn executable. Add the directory containing
`dorn` or `dorn.exe` to your `PATH`. If you installed with Cargo, use the
[Cargo bin directory](getting-started/installation.md#build-from-source).
Open a new terminal and run `dorn --version`.

## Toolchains and compilers

```text
error: no toolchain found for x86_64-linux-gnu
```

Dorn couldn't find a compiler for the requested target. Run
`dorn toolchain list` to see which compilers it detects and `dorn abi show`
to see the host target. Install a compiler for the requested target. See
[platforms and toolchains](getting-started/platforms.md#set-up-your-host) for
what to install.

### Configuration failure

```text
error: cmake configure failed (exit status: 1); log: "/home/you/.cache/dorn/build/<build-key>/build/dorn-configure.log"
```

The lines after this message show the end of CMake's output. Open the
`dorn-configure.log` file at the path in the error to read the full output
and find the first CMake error, such as a missing SDK or an unsupported
compiler option. Fix the reported problem, then retry with
`dorn build -v` or `dorn install -v`, using the command that failed.

## Lockfiles and offline mode

### Missing lockfile

```text
error: lockfile "./dorn.lock" is missing; run dorn lock
```

Run `dorn lock` from the project directory to create the lockfile before
running `dorn fetch` or `dorn build`.

### Lockfile would change

```text
error: lockfile "./dorn.lock" would change; run dorn lock without --locked
```

Your current inputs would produce a different lockfile. If the changes are
intentional, run `dorn lock` without `--locked`. Review the changes to
`dorn.lock` before you commit it.

### Missing offline inputs

```text
error: registry metadata or source is unavailable offline: git-index/v1/manifest.json at <revision> is not cached
```

The cache is missing registry metadata or a source archive. While connected,
run `dorn lock` if you don't have a lockfile, then run `dorn fetch` without
`--offline` for the target you plan to build. If you enabled offline mode
through your environment or [configuration file](reference/configuration.md),
turn it off before fetching.
See [work offline](guides/offline-workflows.md) for the full workflow.

## Integrity and verification

### Archive download returns a web page

```text
error: expected an archive, got HTML from <URL>
```

The server returned a web page instead of the source archive, such as a bot
check, a sign-in page, or a mirror error. Open the URL in a browser to see
what the server returned. If the registry offers another trusted mirror for
the same archive, use that mirror. Report the failing URL to the registry
maintainer so they can update the source location.

### Source checksum mismatch

```text
error: source checksum mismatch: expected <expected-digest>, got <actual-digest>
```

The downloaded bytes don't match the expected checksum. Check that you're
using the intended registry or mirror and inspect the source URL in
`dorn.lock`. If the archive has changed unexpectedly, investigate with the
package or registry maintainer before you retry. Don't replace the checksum
just to make the build pass.

### Installed files are missing or modified

```text
error: installed files are missing or modified: ["/home/you/project/.dorn/prefix/include/zlib.h"]
```

A file differs from what Dorn installed, or it no longer exists. Inspect
the paths reported by `dorn install --verify` and back up any changes you
want to keep. To get a clean copy without changing those files, run
`dorn install --prefix <absolute-path-to-new-directory>` with a new prefix.

## Sandboxing

```text
error: recipe step sandbox is unavailable; install bubblewrap on Linux or pass --allow-unsandboxed
```

The recipe runs a command that Dorn can't sandbox on this machine. On Linux,
install bubblewrap and make sure `bwrap` is on your `PATH`. If you can't use a
sandbox, review the recipe first. Use `dorn install --allow-unsandboxed` only
if you trust the recipe to run with your permissions.

## Binary caches

```text
warning: ignoring unsigned or untrusted remote cache entry <entry-path>
```

Dorn couldn't verify the entry's signature and won't reuse the artifact. A
`[cache].remote` URL alone doesn't establish trust. In `dorn.toml`, set
`trusted-keys` in the `[cache]` table to the public keys you trust, each in
`ed25519:<base64>` format. Ask the cache operator to confirm the key and check
who signed the entry. See the
[binary cache configuration reference](reference/binary-cache.md).
