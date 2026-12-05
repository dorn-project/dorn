# Offline locking

From this directory, with `dorn` on PATH:

```sh
dorn lock --offline
dorn lock --offline --locked
dorn sbom --offline
```

The first command writes `dorn.lock` from the bundled local index. The second
checks that resolving the same inputs leaves the lock unchanged. The last
prints the host target's locked dependency graph as CycloneDX JSON; use
`--target x86_64-linux-gnu` to select one of the declared targets explicitly.

This example demonstrates resolution and SBOM export only. The source
archive is intentionally not included, so it does not demonstrate `fetch`,
`build`, or `install`. No network or C/C++ toolchain is required.
