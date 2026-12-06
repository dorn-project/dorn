---
title: Migrate from Conan or vcpkg
description: Import existing project and recipe metadata, then review the result before building.
---

# Migrate from Conan or vcpkg

Dorn reads supported Conan and vcpkg metadata without running foreign Python
or CMake scripts. It writes new files and doesn't overwrite files that
already exist. Treat the result as a starting point and review what needs
manual conversion.

## Import a project

Run the command for your package manager. For Conan, use `conanfile.txt` or
`conanfile.py`. For vcpkg, use `vcpkg.json`. For example:

```sh
dorn migrate conan conanfile.txt --out migrated-conan
dorn migrate vcpkg vcpkg.json --out migrated-vcpkg
```

Each run writes `dorn.toml` and `MIGRATION.md` in its output directory.
If the manifest imports dependencies, replace the placeholder registry
location with a registry containing the translated packages.

## Adjust package names

For both ecosystems, Dorn maps `zlib` to `madler/zlib`, `fmt` to
`fmtlib/fmt`, and `spdlog` to `gabime/spdlog`. These are migration
mappings, not a claim that your configured registry contains those names.
For example, the official registry uses the name `zlib` for that package.

To override a mapping, save an ecosystem-qualified key in a TOML file
such as `map.toml`:

```toml
"conan:zlib" = "zlib"
```

Then use the file with a new output directory:

```sh
dorn migrate conan conanfile.txt --out migrated-with-map --map map.toml
```

## Import a recipe

Pass a directory containing Conan's `conandata.yml` or a vcpkg
`portfile.cmake`. For example:

```sh
dorn migrate vcpkg ports/zlib --out migrated-port
```

By default, Dorn writes draft metadata without downloading source
archives. Use `--fetch` with a new output directory when you want Dorn to
download the archives, verify the upstream checksums, and generate usable
local registry entries for supported conversions. You can't combine
`--fetch` with `--offline`.

## Review the import

- Read `MIGRATION.md` for items Dorn couldn't translate, such as dynamic
  Conan logic or unsupported vcpkg platform expressions.
- Check the generated dependency names, version ranges, target conditions,
  and registry location against your original project.
- For recipes, review the source checksums, patches, build options, and
  any install steps that need manual work.
- Run `dorn lock` and `dorn install` only after the manifest points at
  the intended packages. Then build and test your project.
