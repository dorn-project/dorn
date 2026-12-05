"""Cold builds, fresh binary-cache restores, and consumer prefixes."""

import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import platform
import re
import shutil
import tarfile
from urllib.request import urlopen

from bench.solver import universe


def bytes_in(root, *, prefix=False):
    total = 0
    seen = set()
    for here, dirs, files in os.walk(root):
        dirs[:] = [d for d in dirs if not (Path(here) / d).is_symlink()]
        for name in files:
            path = Path(here) / name
            try:
                info = path.stat() if prefix else path.lstat()
            except FileNotFoundError:
                if prefix and path.is_symlink():
                    continue
                raise
            key = (info.st_dev, info.st_ino)
            if (prefix or not path.is_symlink()) and (not info.st_ino or key not in seen):
                seen.add(key)
                total += info.st_size
    return total


def measured(session, argv):
    return session.call(argv, measured=True)[1]


def dorn_registry(work, sources, libraries):
    import blake3

    upstream = {
        "zlib": ("recipe", ""),
        "fmt": ("cmake", '"cmake.FMT_TEST" = "OFF", "cmake.FMT_DOC" = "OFF"'),
        "lz4": ("recipe", ""),
    }
    registry = work / "registry"
    universe.dump(registry / "config.toml", 'index = 1\nprotocol = "dorn"\nurl = "https://compare.invalid/"\n')
    lines = ['[package]\nname = "bench-consumer"\nversion = "1.0.0"', '[registries.local]\nurl = "./registry"',
             '[dependencies]']
    for name, spec in libraries.items():
        archive = sources[name]
        staged = registry / archive.name
        sha256 = f'sha256 = "{spec["sha256"]}"'
        backend, options = upstream[name]
        if backend == "recipe":
            with (tarfile.open(archive, "r:gz") as original, staged.open("wb") as file,
                  gzip.GzipFile(filename="", mode="wb", fileobj=file, mtime=0) as compressed,
                  tarfile.open(fileobj=compressed, mode="w|") as output):
                for item in original:
                    output.addfile(item, original.extractfile(item) if item.isfile() else None)
                recipe = (Path(__file__).resolve().parent / f"consumer/{name}-recipe.toml").read_text()
                recipe += f'\n[source]\nurl = "{spec["url"]}"\nchecksum = "blake3:{blake3.blake3(archive.read_bytes()).hexdigest()}"\n'
                recipe = recipe.encode()
                item = tarfile.TarInfo(f'{name}-{spec["version"]}/recipe.toml')
                item.size = len(recipe)
                output.addfile(item, io.BytesIO(recipe))
            sha256 = ""
        else:
            shutil.copyfile(archive, staged)
        digest = blake3.blake3(staged.read_bytes()).hexdigest()
        universe.dump(registry / "index" / f"{name}.toml", f'''[[version]]
version = "{spec["version"]}"
archive = "{archive.name}"
checksum = "blake3:{digest}"
{sha256}
build = {{ backend = "{backend}", options = {{ {options} }} }}
''')
        lines.append(f'{name} = {{ version = "={spec["version"]}", registry = "local" }}')
    universe.dump(work / "dorn.toml", "\n".join(lines) + "\n")


def run_dorn(session, libraries, sources, failed):
    work = session.work
    dorn_registry(work, sources, libraries)
    session.call(session.dorn("lock"))
    text, cold = session.call(session.dorn("build"), measured=True)
    if text.count("built ") != len(libraries):
        raise failed("not all Dorn libraries were built from source")
    text, warm = session.call(session.dorn("build"), measured=True)
    if text.count("cached ") != len(libraries):
        raise failed("not all Dorn libraries were cache hits")
    install = measured(session, session.dorn("install"))
    prefix = work / ".dorn/prefix"
    return cold, warm, install, [prefix], ["dorn-cache"]


def run_conan(session, libraries, tools, jobs, failed):
    work = session.work
    cci = tools / "cci"
    if not (cci / "recipes").is_dir():
        raise failed("pinned Conan Center recipe checkout missing")
    session.conan_profile()
    for name, info in libraries.items():
        session.call(["export", cci / "recipes" / name / "all", "--version", info["version"]])
    universe.dump(work / "conanfile.txt", "[requires]\n" +
                  "".join(f"{name}/{spec['version']}\n" for name, spec in libraries.items()))
    flags = ["--no-remote", "-c", f"tools.build:jobs={jobs}", "-s", "build_type=Release"]
    cold = measured(session, ["install", ".", *flags, "--build=missing"])
    # Conan diagnostics are written to stderr; --build=never enforces a cache-only warm path.
    warm = measured(session, ["install", ".", *flags, "--build=never"])
    deployed = work / "deployed"
    install = measured(session, ["install", ".", *flags, "--build=never",
                                 "--deployer=full_deploy", "--deployer-folder", deployed])
    prefixes = sorted(p.parent for p in deployed.rglob("include") if p.is_dir())
    return cold, warm, install, prefixes, ["conan-home"]


def run_vcpkg(session, libraries, pins, jobs, failed):
    work = session.work
    session.env["VCPKG_MAX_CONCURRENCY"] = str(jobs)
    universe.save(work / "vcpkg.json", {
        "name": "bench-consumer",
        "version": "1.0.0",
        "builtin-baseline": pins["vcpkg"]["commit"],
        "dependencies": list(libraries),
        "overrides": [{"name": name, "version": spec["version"] + ("#1" if name == "fmt" else "")}
                      for name, spec in libraries.items()],
    })
    binaries = work / "vcpkg-binaries"
    binaries.mkdir()
    cache = ["--binarysource=clear", f"--binarysource=files,{binaries},readwrite"]
    cold = measured(session, session.vcpkg(*cache))
    restored = work / "restored"
    warm = measured(session, session.vcpkg("--binarysource=clear", f"--binarysource=files,{binaries},read",
                                         "--only-binarycaching", install=restored))
    prefixes = [p for p in restored.iterdir() if (p / "include").is_dir()]
    return cold, warm, None, prefixes, ["installed", "buildtrees", "packages", "vcpkg-binaries", "vcpkg-downloads"]


def run_spack(session, libraries, jobs, failed):
    work = session.work
    session.env["SPACK_DISABLE_LOCAL_CONFIG"] = "1"
    config_dir = Path(session.env["SPACK_USER_CONFIG_PATH"])
    specs = [f"{name}@={spec['version']}" + ("~shared" if name in ("zlib", "fmt") else " libs=static")
             for name, spec in libraries.items()]
    env = work / "spack-env"
    # Spack 0.23 still reads site scope with local config disabled; replace its package settings.
    universe.dump(env / "spack.yaml", "spack:\n  view: false\n  packages:: {}\n" +
                  f"  include: [{json.dumps(str(config_dir))}]\n  specs:\n" +
                  "".join(f"  - '{spec}'\n" for spec in specs))
    session.spack_config(jobs=jobs, env=env)
    # Only the benchmark's explicitly detected developer tools may be external.
    session.call(["-e", env, "external", "find", "cmake", "gmake", "pkgconfig"])
    cold = measured(session, ["-e", env, "install", "--no-cache", "--fail-fast", "-j", jobs])
    mirror = work / "spack-binaries"
    mirror.mkdir()
    session.call(["-e", env, "buildcache", "push", "--unsigned", "--update-index", "--fail-fast",
                  mirror.as_uri(), *specs])
    session.call(["-e", env, "mirror", "add", "--unsigned", "bench-local", mirror.as_uri()])
    config = config_dir / "config.yaml"
    original = config.read_text()
    universe.dump(config, original.replace("spack-opt", "spack-restored"))
    warm = measured(session, ["-e", env, "install", "--cache-only", "--only-concrete", "--fail-fast", "-j", jobs])
    prefix = work / "spack-view"
    install = measured(session, ["-e", env, "view", "-d", "false", "copy", prefix, *libraries])
    return cold, warm, install, [prefix], ["spack-opt", "spack-restored", "spack-binaries", "spack-sources", "spack-stage",
                                           "spack-bootstrap", "spack-misc"]


def consumer(session, prefixes, windows):
    directory = Path(__file__).resolve().parent / "consumer"
    build_dir = session.work / "consumer-build"
    cmake = shutil.which("cmake") or "cmake"
    roots = ";".join(p.as_posix() for p in prefixes)
    _, configure = session.call(["-S", directory, "-B", build_dir, "-DCMAKE_BUILD_TYPE=Release",
                                 f"-DBENCH_PREFIXES={roots}"], external=[cmake], measured=True)
    _, compile_ = session.call(["--build", build_dir, "--config", "Release"], external=[cmake], measured=True)
    executable = build_dir / ("bench-consumer.exe" if windows else "bench-consumer")
    if windows and not executable.is_file():
        executable = build_dir / "Release/bench-consumer.exe"
    session.call([], external=[str(executable)])
    return configure["seconds"] + compile_["seconds"]


def get_sources(root, libraries):
    paths = {}
    for name, spec in libraries.items():
        suffix = ".zip" if spec["url"].endswith(".zip") else ".tar.gz"
        path = root / f"{name}-{spec['version']}{suffix}"
        root.mkdir(parents=True, exist_ok=True)
        with urlopen(spec["url"], timeout=120) as response, path.open("wb") as archive:
            shutil.copyfileobj(response, archive)
        if hashlib.sha256(path.read_bytes()).hexdigest() != spec["sha256"]:
            raise ValueError(f"{name} archive did not match pinned SHA-256")
        paths[name] = path
    return paths


def build_suite(session_factory, failed, pins, commands, scratch, tools, repeat, jobs):
    libraries = pins["libraries"]
    entries = []
    for tool, command in commands.items():
        item = {"tool": tool, "samples": []}
        entries.append(item)
        if command is None:
            item["status"] = "skipped: executable unavailable"
            continue
        try:
            sources = get_sources(scratch / "sources", libraries) if tool == "dorn" else None
            for i in range(repeat):
                print(f"build: {tool} {i + 1}/{repeat}", flush=True)
                session = session_factory(tool, command, scratch / tool / str(i + 1))
                if tool == "dorn":
                    result = run_dorn(session, libraries, sources, failed)
                elif tool == "conan":
                    result = run_conan(session, libraries, tools, jobs, failed)
                elif tool == "vcpkg":
                    result = run_vcpkg(session, libraries, pins, jobs, failed)
                else:
                    result = run_spack(session, libraries, jobs, failed)
                cold, warm, install, prefixes, storage = result
                if not prefixes:
                    raise failed("no installed prefixes found")
                consumer_seconds = consumer(session, prefixes, platform.system() == "Windows")
                breakdown = {path: bytes_in(session.work / path) for path in storage}
                item["samples"].append({
                    "cold_seconds": cold["seconds"], "cold_rss_bytes": cold["peak_rss_bytes"],
                    "reuse_seconds": warm["seconds"], "reuse_rss_bytes": warm["peak_rss_bytes"],
                    "install_seconds": install["seconds"] if install else None,
                    "install_rss_bytes": install["peak_rss_bytes"] if install else None,
                    "storage_bytes": sum(breakdown.values()), "storage_breakdown": breakdown,
                    "prefix_bytes": sum(bytes_in(p, prefix=True) for p in prefixes), "consumer_passed": True,
                    "consumer_seconds": consumer_seconds,
                })
        except (failed, OSError, ValueError, ImportError) as exc:
            item["status"] = f"failed: {exc}"
            print(item["status"], flush=True)
    return entries
