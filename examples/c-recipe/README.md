# C library and consumer (local publish + recipe build)

This example publishes a minimal C static library (`example/greet`) to a local
Dorn registry, installs it into a consumer project (`example/app`), verifies
the installation receipt, links and runs a C executable, and uninstalls the
library.

It runs completely offline and requires only a C compiler (`cc`, GCC, Clang, or
MSVC) — no CMake or network access is needed.

## Run

From `examples/c-recipe` (using a temporary copy or cleaning up `app/registry/index`,
`app/registry/archives`, `app/dorn.lock`, and `app/.dorn` afterward):

```sh
dorn --manifest-path libgreet/dorn.toml publish --registry app/registry

cd app
dorn install --offline
dorn install --verify
cc main.c -I.dorn/prefix/include .dorn/prefix/lib/libgreet.a -o app
./app
dorn uninstall example/greet
```

Expected output from `./app`:

```text
hello from dorn
```
