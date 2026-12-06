---
title: Secure your builds
description: Choose trusted sources and caches, review dependency changes, and verify installed files.
---

# Secure your builds

Use a checksum to verify that content matches what Dorn expected. A match
doesn't establish trust in the package or its publisher. Review the
code you build and use registries and mirrors you trust.

## Review dependency changes

Commit `dorn.toml` and `dorn.lock` together. Review package versions and
sources when the lockfile changes. In CI, run `dorn lock --locked` before
installing dependencies and stop if the check fails.

Dorn checks that a locked Git registry snapshot and its package data
match the recorded digests. If an archive or registry check fails, verify
the source and talk to the registry operator before retrying. Don't
change a checksum just to make a build pass.

## Limit what builds can do

On Linux with bubblewrap and on macOS with the system sandbox, Dorn runs
custom commands from Dorn recipes in a sandbox. This restricts what those
commands can reach. It doesn't sandbox upstream build systems such as
CMake or MSBuild. Those scripts run with your user permissions.

Keep the sandbox enabled for recipe commands. If the sandbox isn't
available, don't use `--allow-unsandboxed` unless you've reviewed the recipe
and trust what it runs.

## Trust only the cache keys you choose

A remote cache URL alone doesn't establish trust. Set `trusted-keys` in
the project's `[cache]` table using public keys you obtained from a trusted
cache operator. Dorn checks the entry's signature and its contents before
reuse. See [share builds with a binary cache](binary-caches.md) for setup.

## Check installed files

From the same project and using the same prefix as your install, run:

```sh
dorn install --verify
```

Dorn compares installed files to their recorded receipts without rebuilding.
Investigate missing or changed files before reinstalling.

See the [security policy and threat model](../../SECURITY.md) for security
boundaries and private vulnerability reporting.
