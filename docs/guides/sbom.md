---
title: Generate an SBOM
description: Export the locked dependency graph for a target as CycloneDX JSON.
---

# Generate an SBOM

Use a software bill of materials (SBOM) to share the exact dependency graph
with a security scanner or compliance pipeline. Dorn exports the graph from
the lockfile. It doesn't build or install packages to produce the report.

## Export the host dependency graph

From your project directory, create or update the lockfile, then redirect
the report to a file:

```sh
dorn lock
dorn sbom > sbom.cdx.json
```

Dorn writes CycloneDX 1.5 JSON to standard output. You can specify the
default explicitly with `--format cyclonedx-json`. The report lists
components, their versions and package URLs, and their dependency links.
When the lockfile provides them, it also includes source checksums and
license expressions.

## Export for another target

The default target is the host. To report on a different one, use its
target triple. The lockfile must cover that target:

```sh
dorn sbom --target x86_64-linux-gnu > sbom-linux-x64.cdx.json
```

## Use the report in CI

Run `dorn lock --locked` before generating the report so CI fails if the
manifest and lockfile disagree. Save the JSON as a CI artifact alongside
the build it describes. The report has no timestamp by default. Use
`dorn sbom --timestamp` if your process needs the generation time.
