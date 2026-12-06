#!/usr/bin/env python3
"""Run the pinned, isolated package-manager workloads."""

import argparse
from datetime import date, datetime, timezone
import json
import os
from pathlib import Path
import platform
import re
import shlex
import shutil
import signal
import statistics
import subprocess
import sys
from threading import Timer
import time
import tomllib

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
if __package__ in (None, ""):
    sys.path.insert(0, str(REPO))

from bench.compare import check
from bench.solver import universe


PINS = tomllib.loads((HERE / "versions.toml").read_text(encoding="utf-8"))
SYSTEM = platform.system().lower()
ARCH = {"amd64": "x86_64", "arm64": "aarch64"}.get(platform.machine().lower(), platform.machine().lower())
TARGETS = {"linux": "linux-gnu", "darwin": "macos", "windows": "windows-msvc"}
TOOLS = ("dorn", "conan", "vcpkg", "spack")
TIMEOUT = 1800


class Failed(RuntimeError):
    sample = None


class Session:
    compiler_config = None

    def __init__(self, tool, command, work):
        self.tool, self.command, self.work = tool, command, work
        work.mkdir(parents=True, exist_ok=True)
        self.env = {key: value for key, value in os.environ.items()
                    if not key.upper().startswith(("VCPKG_", "SPACK_"))}
        self.env.update({
            "LC_ALL": "C",
            "CMAKE_POLICY_VERSION_MINIMUM": "3.5",
            "CONAN_HOME": str(work / "conan-home"),
            "SPACK_USER_CONFIG_PATH": str(work / "spack-config"),
            "SPACK_USER_CACHE_PATH": str(work / "spack-cache"),
            "VCPKG_DEFAULT_BINARY_CACHE": str(work / "vcpkg-binaries"),
            "VCPKG_DOWNLOADS": str(work / "vcpkg-downloads"),
            "VCPKG_DISABLE_METRICS": "1",
        })
        self.serial = 0

    def call(self, args, *, measured=False, external=None, cwd=None, timeout=TIMEOUT):
        self.serial += 1
        prefix = self.work / f"{self.serial:02d}"
        argv = [*(external or self.command), *map(str, args)]
        if measured and Path("/usr/bin/time").is_file():
            if SYSTEM == "linux":
                argv = ["/usr/bin/time", "-v", "-o", f"{prefix}.time", "--", *argv]
            elif SYSTEM == "darwin":
                argv = ["/usr/bin/time", "-l", *argv]
        try:
            with prefix.with_suffix(".stdout").open("wb") as out, prefix.with_suffix(".stderr").open("wb") as err:
                started = time.perf_counter()
                with subprocess.Popen(argv, cwd=cwd or self.work, env=self.env, stdout=out, stderr=err,
                                      start_new_session=os.name == "posix") as proc:
                    expired = False

                    def kill_tree():
                        nonlocal expired
                        expired = True
                        if os.name == "nt":
                            try:
                                subprocess.run(["taskkill", "/PID", str(proc.pid), "/T", "/F"],
                                               stdout=out, stderr=err, check=False)
                            finally:
                                proc.kill()
                        else:
                            try:
                                os.killpg(proc.pid, signal.SIGKILL)
                            except ProcessLookupError:
                                pass

                    timer = Timer(timeout, kill_tree)
                    timer.start()
                    try:
                        proc.wait()
                        wall = time.perf_counter() - started
                    finally:
                        timer.cancel()
                        timer.join()
                    if expired:
                        raise subprocess.TimeoutExpired(argv, timeout)
        except (OSError, subprocess.TimeoutExpired) as exc:
            raise Failed(f"{Path(argv[0]).name}: {exc.__class__.__name__} (see scratch logs)") from exc
        stderr = prefix.with_suffix(".stderr").read_text(encoding="utf-8", errors="replace")
        stdout = prefix.with_suffix(".stdout").read_text(encoding="utf-8", errors="replace")
        rss = None
        timing = prefix.with_suffix(".time")
        if timing.is_file():
            match = re.search(r"Maximum resident set size \(kbytes\): (\d+)", timing.read_text())
            rss = int(match[1]) * 1024 if match else None
        elif SYSTEM == "darwin":
            match = re.search(r"(\d+)\s+maximum resident set size", stderr)
            rss = int(match[1]) if match else None
        sample = {"seconds": wall, "peak_rss_bytes": rss}
        if proc.returncode:
            messages = (stderr or stdout).strip().splitlines()
            hint = next((line.strip() for line in reversed(messages) if "error" in line.lower()),
                        messages[-1] if messages else "")
            hint = hint.replace(str(self.work), "<work>")
            label = str(args[0]) if args else ""
            failure = Failed(f"{Path((external or self.command)[0]).name} {label} exited {proc.returncode}: {hint}")
            failure.sample = sample
            raise failure
        return (stdout, sample) if measured else stdout

    def dorn(self, *args):
        return ["--cache-dir", self.work / "dorn-cache", "--offline", *args]

    def vcpkg(self, *args, install=None):
        return ["install", f"--triplet={triplet()}",
                f"--x-install-root={install or self.work / 'installed'}",
                f"--x-buildtrees-root={self.work / 'buildtrees'}",
                f"--x-packages-root={self.work / 'packages'}", *args]

    def conan_profile(self):
        self.call(["profile", "detect", "--force"])

    def spack_config(self, *, repo=None, jobs=4, env=None):
        config = Path(self.env["SPACK_USER_CONFIG_PATH"])
        universe.dump(config / "config.yaml", "config:\n" +
                      f"  install_tree:\n    root: {quote(self.work / 'spack-opt')}\n"
                      f"  build_stage: [{quote(self.work / 'spack-stage')}]\n"
                      f"  source_cache: {quote(self.work / 'spack-sources')}\n"
                      f"  misc_cache: {quote(self.work / 'spack-misc')}\n"
                      f"  build_jobs: {jobs}\n")
        universe.dump(config / "concretizer.yaml",
                      "concretizer:\n  reuse: false\n  targets:\n    granularity: generic\n")
        universe.dump(config / "bootstrap.yaml", f"bootstrap:\n  root: {quote(self.work / 'spack-bootstrap')}\n")
        if repo is not None:
            universe.dump(config / "repos.yaml", f"repos:\n  - {quote(repo)}\n")
        if env is not None or Session.compiler_config is None:
            dirs = sorted({str(Path(path).parent)
                           for name in ("gcc", "clang", "gfortran", "cl") if (path := shutil.which(name))})
            if env is not None:
                self.call(["-e", env, "compiler", "find", *dirs])
            else:
                self.call(["--no-env", "compiler", "find", "--scope=user", *dirs])
                Session.compiler_config = [(p.relative_to(config), p.read_text())
                                           for p in config.rglob("compilers.yaml")]
        else:
            for relative, contents in Session.compiler_config:
                universe.dump(config / relative, contents)


def quote(value):
    return json.dumps(str(value))


def triplet():
    machine = {"x86_64": "x64", "aarch64": "arm64"}[ARCH]
    return f"{machine}-{ {'darwin': 'osx', 'windows': 'windows-static-md'}.get(SYSTEM, SYSTEM) }"


def command_for(tool, tools_dir):
    windows = SYSTEM == "windows"
    python = tools_dir / "venv" / ("Scripts/python.exe" if windows else "bin/python")
    defaults = {
        "dorn": [REPO / "target/release" / ("dorn.exe" if windows else "dorn")],
        "vcpkg": [tools_dir / "vcpkg" / ("vcpkg.exe" if windows else "vcpkg")],
        "conan": [tools_dir / "venv" / ("Scripts/conan.exe" if windows else "bin/conan")],
        "spack": [python, tools_dir / "spack/bin/spack"],
    }
    override = os.environ.get("DORN_COMPARE_" + tool.upper())
    command = [override] if override else list(map(str, defaults[tool]))
    if not Path(command[0]).is_file():
        installed = shutil.which(override or tool)
        if not installed:
            return None
        command = [installed]
    if tool == "spack" and len(command) == 2 and not Path(command[1]).is_file():
        return None
    return [os.path.abspath(command[0]), *command[1:]]


def normalize(tool, text, model, work):
    if tool == "dorn":
        entries = [(item["name"], item["version"])
                   for item in tomllib.loads((work / "dorn.lock").read_text())["package"]]
    elif tool == "conan":
        entries = []
        for item in json.loads(text)["graph"]["nodes"].values():
            ref = item.get("ref") or ""
            if "/" in ref:
                entries.append(tuple(ref.split("#", 1)[0].split("/", 1)))
    elif tool == "spack":
        entries = [(item["name"], item["version"]) for item in json.loads(text)["spec"]["nodes"]]
    else:
        entries = re.findall(r"^\s*\*?\s*([a-z0-9][a-z0-9-]*):[^@\s]+@(\d+\.\d+\.\d+)", text, re.MULTILINE)
    chosen = {}
    implicit = {}
    for name, version in entries:
        if name in (universe.ROOT, "conanfile.py"):
            continue
        if name not in model["packages"]:
            if tool == "spack" and not name.startswith(("bench-", "port-")):
                implicit[name] = version
                continue
            raise Failed(f"unexpected non-workload package {name}")
        if name in chosen:
            raise Failed(f"multiple nodes selected for {name}")
        chosen[name] = version
    return chosen, implicit


def conan_python(executable):
    entry = Path(executable)
    if SYSTEM != "windows":
        with entry.open("rb") as script:
            header = script.readline(4096)
        if header.startswith(b"#!"):
            try:
                args = shlex.split(header[2:].decode().strip())
            except ValueError:
                args = []
            if args and Path(args[0]).name == "env":
                args = args[1:]
                if args and args[0] == "-S":
                    args = args[1:]
            if args and re.fullmatch(r"python(?:\d+(?:\.\d+)*)?", Path(args[0]).name):
                if python := shutil.which(args[0]):
                    return [os.path.abspath(python), *args[1:]]
    adjacent = entry.parent / ("python.exe" if SYSTEM == "windows" else "python")
    return [str(adjacent) if adjacent.is_file() else sys.executable]


def resolve(session, model, repeat):
    tool, work = session.tool, session.work
    universe.save(work / "universe.json", model)
    if tool == "dorn":
        universe.dorn(work, model, f"{ARCH}-{TARGETS[SYSTEM]}")
        args = session.dorn("lock")
    elif tool == "conan":
        universe.conan(work, model)
        session.conan_profile()
        session.call([HERE / "export_conan.py", work / "recipes"],
                     external=conan_python(session.command[0]))
        args = ["graph", "info", ".", "--no-remote", "--format=json"]
    elif tool == "vcpkg":
        universe.vcpkg(work, model)
        args = session.vcpkg("--dry-run")
    else:
        universe.spack(work, model)
        session.spack_config(repo=work / "repo")
        args = ["--no-env", "spec", "--json", universe.ROOT]
    # Initialize tool/metadata state, but discard Dorn's reusable solution.
    def rejection(error):
        return tool == "conan" and model["bounded"] and "Version conflict" in str(error)

    try:
        session.call(args)
    except Failed as error:
        if not rejection(error):
            raise
    samples = []
    for i in range(repeat):
        (work / "dorn.lock").unlink(missing_ok=True)
        try:
            text, sample = session.call(args, measured=True)
        except Failed as error:
            if not rejection(error) or error.sample is None:
                raise
            if model.get("family") == "synthetic":
                check.validate(model, dict.fromkeys(model["packages"], "1.0.0"))
            samples.append(error.sample | {"rejected": str(error)})
            continue
        chosen, implicit = normalize(tool, text, model, work)
        universe.save(work / f"solution-{i + 1}.json", chosen)
        samples.append(sample | check.validate(model, chosen) | {"implicit_packages": implicit})
    return samples


def describe(values):
    values = [value for value in values if value is not None]
    if not values:
        return "—"
    return f"{statistics.median(values):.3f} [{min(values):.3f}, {max(values):.3f}]"


def host_info(commands, tools_dir, scratch):
    info = {"cpus": len(os.sched_getaffinity(0)) if hasattr(os, "sched_getaffinity") else os.cpu_count()}
    for tool, command in commands.items():
        if command:
            session = Session(tool, command, scratch / "versions" / tool)
            try:
                info[tool] = session.call(["--version"]).strip().splitlines()[0]
            except (Failed, IndexError):
                commands[tool] = None
    for tool in ("cmake", "ninja", "cc", "c++"):
        if path := shutil.which(tool):
            result = subprocess.run([path, "--version"], capture_output=True, text=True, check=False)
            if result.returncode == 0 and result.stdout:
                info[tool] = result.stdout.splitlines()[0]
    for tool in ("vcpkg", "spack", "cci"):
        if tool == "vcpkg":
            if not commands.get(tool):
                continue
            checkout = Path(commands[tool][0]).resolve().parent
        elif tool == "spack":
            if not commands.get(tool):
                continue
            checkout = Path(commands[tool][-1]).resolve().parent.parent
        else:
            checkout = tools_dir / tool
        if (checkout / ".git").exists() and shutil.which("git"):
            info[f"{tool}_checkout"] = subprocess.check_output(
                ["git", "-C", str(checkout), "rev-parse", "HEAD"], text=True).strip()
    return info


def summary(entries, suite):
    def stats(samples, name, factor=1):
        return describe([s[name] / factor if s.get(name) is not None else None for s in samples])

    if suite in ("resolve", "ecosystem"):
        columns = ["Workload", "Tool", "Wall (s)", "Peak RSS (MiB)", "Packages", "Version distance", "Status"]
    elif suite == "git-registry":
        columns = ["Workload", "Tool", "Wall (s)", "Peak RSS (MiB)", "Locked pkgs", "Cache (MiB)", "Status"]
    elif suite == "build-large":
        columns = ["Tool", "Builds", "Cold (s)", "Binary reuse (s)", "Install/deploy (s)",
                   "Cold RSS (MiB)", "Cache/work/store (MiB)", "Prefix (MiB)", "Status"]
    else:
        columns = ["Tool", "Cold (s)", "Binary reuse (s)", "Install/deploy (s)", "Cold RSS (MiB)",
                   "Cache/work/store (MiB)", "Prefix (MiB)", "Consumer compile (s)", "Status"]
    rows = ["| " + " | ".join(columns) + " |", "|" + "---|" * len(columns)]
    for item in entries:
        samples = item.get("samples", [])
        status = item.get("status", "ok").replace("|", "\\|").replace("\n", " ")
        if suite in ("resolve", "ecosystem"):
            row = [item["workload"], item["tool"], stats(samples, "seconds"), stats(samples, "peak_rss_bytes", 2**20),
                   stats(samples, "packages"), stats(samples, "version_distance"), status]
        elif suite == "git-registry":
            row = [item["workload"], item["tool"], stats(samples, "seconds"), stats(samples, "peak_rss_bytes", 2**20),
                   stats(samples, "packages"), stats(samples, "storage_bytes", 2**20), status]
        elif suite == "build-large":
            row = [item["tool"], stats(samples, "builds_executed"), stats(samples, "cold_seconds"),
                   stats(samples, "reuse_seconds"), stats(samples, "install_seconds"),
                   stats(samples, "cold_rss_bytes", 2**20), stats(samples, "storage_bytes", 2**20),
                   stats(samples, "prefix_bytes", 2**20), status]
        else:
            row = [item["tool"], stats(samples, "cold_seconds"), stats(samples, "reuse_seconds"),
                   stats(samples, "install_seconds"), stats(samples, "cold_rss_bytes", 2**20),
                   stats(samples, "storage_bytes", 2**20), stats(samples, "prefix_bytes", 2**20),
                   stats(samples, "consumer_seconds"), status]
        rows.append("| " + " | ".join(row) + " |")
    if suite == "build-large":
        for item in entries:
            if item.get("tool") == "dorn" and item.get("samples"):
                per_pkg = item["samples"][0].get("per_package_seconds")
                if per_pkg:
                    rows.append("")
                    rows.append("### Dorn per-package cold compile cost (s)")
                    rows.append("| Package | Cold compile (s) |")
                    rows.append("|---|---|")
                    for pkg, sec in per_pkg.items():
                        rows.append(f"| {pkg} | {sec:.3f} |")
                    rows.append(f"| **Sum (sequential)** | **{sum(per_pkg.values()):.3f}** |")
    return "\n".join(rows)


ECOSYSTEM_SEEDS = {
    "vcpkg": (
        "vcpkg",
        ["curl", "harfbuzz", "freetype", "libpng", "protobuf", "abseil", "spdlog", "fmt",
         "libxml2", "openssl", "sqlite3", "zstd", "zlib", "yaml-cpp", "pcre2", "libuv",
         "tiff", "brotli", "bzip2", "expat", "libjpeg-turbo", "libogg", "lz4",
         "nlohmann-json", "catch2", "gtest", "boost-program-options", "libarchive", "grpc"],
    ),
    "conan_center_index": (
        "cci",
        ["libcurl", "harfbuzz", "freetype", "libpng", "protobuf", "abseil", "spdlog", "fmt",
         "libxml2", "openssl", "sqlite3", "zstd", "zlib", "yaml-cpp", "pcre2", "libuv",
         "libtiff", "brotli", "bzip2", "expat", "libjpeg-turbo", "ogg", "lz4",
         "nlohmann_json", "catch2", "gtest", "boost", "libarchive", "grpc"],
    ),
}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--suite", choices=["resolve", "ecosystem", "build", "build-large", "git-registry"], required=True)
    parser.add_argument("--registry-repo", type=Path, default=REPO.parent / "registry")
    parser.add_argument("--repeat", type=int, default=5)
    parser.add_argument("--jobs", type=int,
                        default=len(os.sched_getaffinity(0)) if hasattr(os, "sched_getaffinity") else os.cpu_count() or 1)
    parser.add_argument("--tools", nargs="+", choices=TOOLS, default=list(TOOLS))
    parser.add_argument("--sizes", nargs="+", choices=universe.SIZES, default=list(universe.SIZES))
    parser.add_argument("--tools-dir", type=Path, default=Path.home() / "dorn-compare-tools")
    parser.add_argument("--scratch", type=Path, default=Path.home() / "dorn-compare-runs")
    parser.add_argument("--results", type=Path, default=HERE.parent / "results" / "compare")
    args = parser.parse_args()
    if min(args.repeat, args.jobs) < 1:
        parser.error("--repeat and --jobs must be positive")
    if SYSTEM not in TARGETS or ARCH not in ("x86_64", "aarch64"):
        parser.error(f"unsupported host combination: {SYSTEM} {ARCH}")
    run_id = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%S%fZ")
    scratch = args.scratch.resolve() / f"{args.suite}-{run_id}"
    print(f"Scratch and raw logs: {scratch}", flush=True)
    tools_dir = args.tools_dir.resolve()
    commands = {tool: command_for(tool, tools_dir) for tool in args.tools}
    system_tools = host_info(commands, tools_dir, scratch)
    entries = []
    if args.suite == "resolve":
        for size in args.sizes:
            for bounded in [False, True]:
                model = universe.generate(size, PINS["baseline"]["seed"], bounded)
                label = f"{size} / {'bounded' if bounded else 'lower-only'}"
                for tool, command in commands.items():
                    print(f"{label}: {tool}", flush=True)
                    item = {"workload": label, "tool": tool}
                    entries.append(item)
                    if command is None:
                        item["status"] = "skipped: executable unavailable"
                    elif tool == "vcpkg" and bounded:
                        item["status"] = "skipped: no dependency upper bounds"
                    else:
                        try:
                            session = Session(tool, command, scratch / f"{size}-{int(bounded)}" / tool)
                            item["samples"] = resolve(session, model, args.repeat)
                            if any("rejected" in s for s in item["samples"]):
                                item["status"] = "rejected satisfiable graph: version conflict"
                        except (Failed, ValueError, KeyError) as exc:
                            item["status"] = f"failed: {exc}"
                            print(item["status"], flush=True)
    elif args.suite == "ecosystem":
        from bench.solver import real_universe
        for kind, (subdir, seeds) in ECOSYSTEM_SEEDS.items():
            repo_path = tools_dir / subdir
            if not (repo_path / ".git").exists():
                for tool in commands:
                    entries.append({"workload": f"{kind}-real", "tool": tool,
                                    "status": f"skipped: {subdir} checkout missing"})
                continue
            model = real_universe.extract(repo_path, kind, limit=40, releases=8, seeds=seeds)
            label = f"{kind} ({model['size']} pkgs, {'bounded' if model['bounded'] else 'lower-only'})"
            for tool, command in commands.items():
                print(f"{label}: {tool}", flush=True)
                item = {"workload": label, "tool": tool, "provenance": model["provenance"]}
                entries.append(item)
                if command is None:
                    item["status"] = "skipped: executable unavailable"
                elif tool == "vcpkg" and model["bounded"]:
                    item["status"] = "skipped: no dependency upper bounds"
                else:
                    try:
                        session = Session(tool, command, scratch / kind / tool)
                        item["samples"] = resolve(session, model, args.repeat)
                        if any("rejected" in s for s in item["samples"]):
                            item["status"] = "rejected satisfiable graph: version conflict"
                    except (Failed, ValueError, KeyError) as exc:
                        item["status"] = f"failed: {exc}"
                        print(item["status"], flush=True)
    elif args.suite == "git-registry":
        from bench.compare.git_registry import git_registry_suite
        entries = git_registry_suite(Session, Failed, commands.get("dorn"), scratch, args.registry_repo, args.repeat)
    elif args.suite == "build-large":
        from bench.compare.build_large import build_large_suite
        entries = build_large_suite(Session, Failed, PINS, commands, scratch, tools_dir, args.repeat, args.jobs)
    else:
        from bench.compare.build import build_suite
        entries = build_suite(Session, Failed, PINS, commands, scratch, tools_dir, args.repeat, args.jobs)
    host = "macos" if SYSTEM == "darwin" else SYSTEM
    stem = args.results / f"{date.today()}-{host}-{ARCH}"
    json_path, md_path = stem.with_suffix(".json"), stem.with_suffix(".md")
    record = json.loads(json_path.read_text()) if json_path.exists() else {}
    record["schema"] = 1
    record[args.suite] = {"platform": platform.platform(), "python": platform.python_version(),
                          "pins": PINS, "actual_tools": system_tools, "repeat": args.repeat, "jobs": args.jobs,
                          "entries": entries}
    universe.save(json_path, record)
    lines = [f"# Dorn comparative baseline — {host} {ARCH} ({date.today()})",
             "Values are median [min, max]. Numbers are not directly comparable where phases differ."]
    for name in ("resolve", "ecosystem", "build", "build-large", "git-registry"):
        if name in record:
            data = record[name]
            lines.extend([f"## {name.capitalize()} ({data['repeat']} repeats)", summary(data["entries"], name)])
    lines.append("See [methodology and limitations](../../compare/README.md).")
    universe.dump(md_path, "\n\n".join(lines) + "\n")
    print(summary(entries, args.suite))
    return int(any(item.get("status", "").startswith("failed") for item in entries))


if __name__ == "__main__":
    sys.exit(main())
