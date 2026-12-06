---
title: Migrating from Conan or vcpkg
description: Import existing C and C++ projects and recipes into Dorn.
---

# Migrating from Conan or vcpkg

`dorn migrate` imports Conan and vcpkg projects and recipes **statically** —
it never executes `conanfile.py` Python code or `portfile.cmake` CMake scripts.
It writes new files only and never modifies your existing project files.

## Migrating a project

Conan (`conanfile.txt` or `conanfile.py`):

```sh
dorn migrate conan path/to/conanfile.txt --out migrated/
```

vcpkg (`vcpkg.json`):

```sh
dorn migrate vcpkg path/to/vcpkg.json --out migrated/
```

Both commands generate:

- `migrated/dorn.toml`: translated manifest with dependencies and target
  conditions.
- `migrated/MIGRATION.md`: report listing imported dependencies, built-in or
  custom name mappings, and any items requiring manual review.

If the project has imported dependencies, `dorn.toml` points its registry alias
at a placeholder `./registry`. Populate that registry or edit the URL before
running `dorn lock`.

## Custom package name mappings

Pass `--map <file.toml>` to map foreign package names to Dorn package names.
Built-in mappings exist for `zlib`, `fmt`, and `spdlog`; unmapped packages fall
back to their ecosystem namespace.

```toml
# map.toml
"conan:fmt" = "vendor/fmt"
"vcpkg:zlib" = "madler/zlib"
```

```sh
dorn migrate conan path/to/conanfile.txt --out migrated/ --map map.toml
```

## Importing recipes

When the input directory contains a `conandata.yml` (Conan) or `portfile.cmake`
(vcpkg), `dorn migrate` switches to recipe conversion. Passing a parent
directory of recipe folders imports immediate children into one shared
registry.

- By default, migration runs offline and writes draft files (`index-draft.toml`,
  plus a `recipe.toml` skeleton if no CMake/Meson backend was recognized).
- Pass `--fetch` (incompatible with `--offline`) to download HTTPS source
  archives, verify upstream SHA-512/SHA-256 pins, compute BLAKE3 digests, and
  emit loadable local registry entries.

## Known limitations

- Dynamic Conan Python logic, Conan options/tools, and non-trivial version
  ranges require manual review in `MIGRATION.md`.
- vcpkg host tools, overrides, nonzero dependency port revisions, and
  unsupported platform tokens are flagged rather than guessed.
- Patches and custom packaging steps in foreign recipes are reported as partial
  conversions — review `MIGRATION.md` and inspect upstream build scripts before
  using converted recipes in production.
- vcpkg Git-tree registries are not supported.
