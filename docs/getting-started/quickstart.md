---
title: Build your first project with Dorn
description: Install zlib from the official Dorn registry and link it into a small C program.
---

# Build your first project with Dorn

Start with an empty project and build a C program that prints the version of
zlib it links to. You don't need a checkout of the Dorn repository.

## Before you begin

- [Install Dorn](installation.md).
- Install Git with SHA-256 repository support, CMake 3.15 or later, and a C
  compiler. See [platforms and toolchains](platforms.md) for compiler setup.
  On Windows, use a Developer PowerShell for Visual Studio.
- Use an internet connection to fetch the official registry and zlib source.

## Create a project

Create a directory and initialize it:

```sh
mkdir hello-zlib
cd hello-zlib
dorn init
```

Dorn creates `dorn.toml` in the current directory with the project name, its
version, and the default registry:

```toml
[package]
name = "hello-zlib"
version = "0.1.0"

[registries.default]
protocol = "git"
```

The default Git registry points to the
[official Dorn registry](https://github.com/dorn-project/registry).
See the [init command reference](../reference/cli/init.md) for its options.

## Add and install zlib

In `dorn.toml`, add zlib to `[dependencies]`. Create the table if it's missing:

```toml
[dependencies]
zlib = "^1.4"
```

Install the dependency:

```sh
dorn install
```

Dorn pins the exact resolved version in `dorn.lock` and installs the zlib
headers and library in `.dorn/prefix`. Look for a line like this one, with
your project's absolute path:

```text
installed zlib 1.4.0+dorn.1 -> /home/you/hello-zlib/.dorn/prefix
```

## Link and run your program

Save this program as `main.c` in the project directory:

```c
#include <stdio.h>
#include <zlib.h>

int main(void) {
    printf("zlib %s\n", zlibVersion());
    return 0;
}
```

Save this build file as `CMakeLists.txt`:

```cmake
cmake_minimum_required(VERSION 3.15)
project(hello_zlib C)

find_package(ZLIB CONFIG REQUIRED COMPONENTS static)
add_executable(hello main.c)
target_link_libraries(hello PRIVATE ZLIB::ZLIBSTATIC)
```

Pass the Dorn install prefix to CMake so it can find the zlib package:

```sh
cmake -S . -B build "-DCMAKE_PREFIX_PATH=$PWD/.dorn/prefix"
cmake --build build --config Release
```

On Linux or macOS, run `./build/hello`. With a Visual Studio generator
on Windows, run `.\build\Release\hello.exe`.

On Linux or macOS, you can also compile the same program directly:

```sh
cc main.c -I.dorn/prefix/include -L.dorn/prefix/lib -lz -o hello
./hello
```

The registry version includes a packaging suffix. The library itself reports
its version as 1.4, so either executable prints:

```text
zlib 1.4
```

## Next steps

- Commit `dorn.toml` and `dorn.lock` so others can use the same dependency version.
- [Manage project dependencies](../guides/managing-dependencies.md) as your project grows.
- [Work offline](../guides/offline-workflows.md) after preparing your dependencies.
