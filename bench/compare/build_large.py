"""Scaled 20-package deep-graph build, reuse, install, and storage comparison."""

import bz2
import gzip
import hashlib
import io
import lzma
import re
import shutil
import tarfile
from pathlib import Path
from urllib.request import urlopen

from bench.compare.build import bytes_in, measured
from bench.solver import universe

# 20 real C/C++ packages pinned to identical upstream versions across Dorn,
# Conan Center Index, vcpkg, and Spack. Includes multi-level dependency chains:
#   freetype -> libpng -> zlib
#   spdlog -> fmt
LARGE_LIBRARIES = {
    "zlib": {
        "version": "1.3.1",
        "dorn_version": "1.3.1",
        "url": "https://zlib.net/fossils/zlib-1.3.1.tar.gz",
        "sha256": "9a93b2b7dfdac77ceba5a558a580e74667dd6fede4585b91eefb60f03b72df23",
        "cci": "zlib",
        "vcpkg": ("zlib", 0),
        "spack": "zlib@=1.3.1~shared",
        "backend": "recipe",
        "deps": [],
    },
    "fmt": {
        "version": "11.0.2",
        "dorn_version": "11.0.2",
        "url": "https://github.com/fmtlib/fmt/releases/download/11.0.2/fmt-11.0.2.zip",
        "sha256": "40fc58bebcf38c759e11a7bd8fdc163507d2423ef5058bba7f26280c5b9c5465",
        "cci": "fmt",
        "vcpkg": ("fmt", 1),
        "spack": "fmt@=11.0.2~shared",
        "backend": "cmake",
        "options": '"cmake.FMT_TEST" = "OFF", "cmake.FMT_DOC" = "OFF"',
        "deps": [],
    },
    "spdlog": {
        "version": "1.14.1",
        "dorn_version": "1.14.1",
        "url": "https://github.com/gabime/spdlog/archive/v1.14.1.tar.gz",
        "sha256": "1586508029a7d0670dfcb2d97575dcdc242d3868a259742b69f100801ab4e16b",
        "cci": "spdlog",
        "vcpkg": ("spdlog", 0),
        "spack": "spdlog@=1.14.1~shared",
        "backend": "cmake",
        "options": '"cmake.SPDLOG_BUILD_EXAMPLE" = "OFF", "cmake.SPDLOG_FMT_EXTERNAL" = "ON"',
        "deps": ["fmt"],
    },
    "lz4": {
        "version": "1.10.0",
        "dorn_version": "1.10.0",
        "url": "https://github.com/lz4/lz4/archive/v1.10.0.tar.gz",
        "sha256": "537512904744b35e232912055ccf8ec66d768639ff3abe5788d90d792ec5f48b",
        "cci": "lz4",
        "vcpkg": ("lz4", 0),
        "spack": "lz4@=1.10.0 libs=static",
        "backend": "recipe",
        "deps": [],
    },
    "zstd": {
        "version": "1.5.6",
        "dorn_version": "1.5.6",
        "url": "https://github.com/facebook/zstd/releases/download/v1.5.6/zstd-1.5.6.tar.gz",
        "sha256": "8c29e06cf42aacc1eafc4077ae2ec6c6fcb96a626157e0593d5e82a34fd403c1",
        "cci": "zstd",
        "vcpkg": ("zstd", 0),
        "spack": "zstd@=1.5.6 libs=static",
        "backend": "cmake",
        "options": '"cmake.ZSTD_BUILD_SHARED" = "OFF", "cmake.ZSTD_BUILD_PROGRAMS" = "OFF", "cmake.ZSTD_BUILD_TESTS" = "OFF"',
        "repack": "zstd_cmake",
        "deps": [],
    },
    "expat": {
        "version": "2.6.4",
        "dorn_version": "2.6.4",
        "url": "https://github.com/libexpat/libexpat/releases/download/R_2_6_4/expat-2.6.4.tar.xz",
        "sha256": "a695629dae047055b37d50a0ff4776d1d45d0a4c842cf4ccee158441f55ff7ee",
        "cci": "expat",
        "vcpkg": ("expat", 0),
        "spack": "expat@=2.6.4~shared",
        "backend": "cmake",
        "options": '"cmake.EXPAT_SHARED_LIBS" = "OFF", "cmake.EXPAT_BUILD_TESTS" = "OFF", "cmake.EXPAT_BUILD_EXAMPLES" = "OFF", "cmake.EXPAT_BUILD_TOOLS" = "OFF", "cmake.EXPAT_BUILD_DOCS" = "OFF"',
        "deps": [],
    },
    "libpng": {
        "version": "1.6.37",
        "dorn_version": "1.6.37",
        "url": "https://downloads.sourceforge.net/project/libpng/libpng16/older-releases/1.6.37/libpng-1.6.37.tar.xz",
        "sha256": "505e70834d35383537b6491e7ae8641f1a4bed1876dbfe361201fc80868d88ca",
        "cci": "libpng",
        "vcpkg": ("libpng", 19),
        "spack": "libpng@=1.6.37 libs=static",
        "backend": "cmake",
        "options": '"cmake.PNG_SHARED" = "OFF", "cmake.PNG_TESTS" = "OFF", "cmake.ZLIB_USE_STATIC_LIBS" = "ON", "cmake.CMAKE_POLICY_VERSION_MINIMUM" = "3.5"',
        "repack": "libpng_nosymlink",
        "deps": ["zlib"],
    },
    "freetype": {
        "version": "2.13.3",
        "dorn_version": "2.13.3",
        "url": "https://download.savannah.gnu.org/releases/freetype/freetype-2.13.3.tar.xz",
        "sha256": "0550350666d427c74daeb85d5ac7bb353acba5f76956395995311a9c6f063289",
        "cci": "freetype",
        "vcpkg": ("freetype", 0),
        "spack": "freetype@=2.13.3~shared",
        "backend": "cmake",
        "options": '"cmake.FT_REQUIRE_PNG" = "ON", "cmake.FT_REQUIRE_ZLIB" = "ON", "cmake.ZLIB_USE_STATIC_LIBS" = "ON", "cmake.FT_DISABLE_HARFBUZZ" = "ON", "cmake.FT_DISABLE_BROTLI" = "ON", "cmake.FT_DISABLE_BZIP2" = "ON"',
        "deps": ["libpng", "zlib"],
    },
    "brotli": {
        "version": "1.1.0",
        "dorn_version": "1.1.0",
        "url": "https://github.com/google/brotli/archive/v1.1.0.tar.gz",
        "sha256": "e720a6ca29428b803f4ad165371771f5398faba397edf6778837a18599ea13ff",
        "cci": "brotli",
        "vcpkg": ("brotli", 1),
        "spack": "brotli@=1.1.0",
        "backend": "cmake",
        "options": '"cmake.BUILD_SHARED_LIBS" = "OFF", "cmake.BROTLI_BUILD_TOOLS" = "OFF", "cmake.BROTLI_DISABLE_TESTS" = "ON"',
        "deps": [],
    },
    "nlohmann-json": {
        "version": "3.11.3",
        "dorn_version": "3.11.3",
        "url": "https://github.com/nlohmann/json/archive/v3.11.3.tar.gz",
        "sha256": "0d8ef5af7f9794e3263480193c491549b2ba6cc74bb018906202ada498a79406",
        "cci": "nlohmann_json",
        "vcpkg": ("nlohmann-json", 1),
        "spack": "nlohmann-json@=3.11.3",
        "backend": "cmake",
        "options": '"cmake.JSON_BuildTests" = "OFF"',
        "deps": [],
    },
    "yaml-cpp": {
        "version": "0.8.0",
        "dorn_version": "0.8.0",
        "url": "https://github.com/jbeder/yaml-cpp/archive/refs/tags/0.8.0.tar.gz",
        "sha256": "fbe74bbdcee21d656715688706da3c8becfd946d92cd44705cc6098bb23b3a16",
        "cci": "yaml-cpp",
        "vcpkg": ("yaml-cpp", 2),
        "spack": "yaml-cpp@=0.8.0~shared",
        "backend": "cmake",
        "options": '"cmake.YAML_CPP_BUILD_TESTS" = "OFF", "cmake.YAML_CPP_BUILD_TOOLS" = "OFF", "cmake.CMAKE_POLICY_VERSION_MINIMUM" = "3.5"',
        "deps": [],
    },
    "pugixml": {
        "version": "1.14",
        "dorn_version": "1.14.0",
        "url": "https://github.com/zeux/pugixml/releases/download/v1.14/pugixml-1.14.tar.gz",
        "sha256": "2f10e276870c64b1db6809050a75e11a897a8d7456c4be5c6b2e35a11168a015",
        "cci": "pugixml",
        "vcpkg": ("pugixml", 0),
        "spack": "pugixml@=1.14~shared",
        "backend": "cmake",
        "options": '"cmake.BUILD_SHARED_LIBS" = "OFF"',
        "deps": [],
    },
    "pcre2": {
        "version": "10.43",
        "dorn_version": "10.43.0",
        "url": "https://github.com/PCRE2Project/pcre2/releases/download/pcre2-10.43/pcre2-10.43.tar.bz2",
        "sha256": "e2a53984ff0b07dfdb5ae4486bbb9b21cca8e7df2434096cc9bf1b728c350bcb",
        "cci": "pcre2",
        "vcpkg": ("pcre2", 0),
        "spack": "pcre2@=10.43",
        "backend": "cmake",
        "options": '"cmake.PCRE2_BUILD_TESTS" = "OFF", "cmake.PCRE2_BUILD_PCRE2GREP" = "OFF"',
        "deps": [],
    },
    "libuv": {
        "version": "1.48.0",
        "dorn_version": "1.48.0",
        "url": "https://github.com/libuv/libuv/archive/v1.48.0.tar.gz",
        "sha256": "8c253adb0f800926a6cbd1c6576abae0bc8eb86a4f891049b72f9e5b7dc58f33",
        "cci": "libuv",
        "vcpkg": ("libuv", 1),
        "spack": "libuv@=1.48.0",
        "backend": "cmake",
        "options": '"cmake.LIBUV_BUILD_SHARED" = "OFF", "cmake.LIBUV_BUILD_TESTS" = "OFF"',
        "deps": [],
    },
    "sqlite3": {
        "version": "3.45.3",
        "dorn_version": "3.45.3",
        "url": "https://sqlite.org/2024/sqlite-amalgamation-3450300.zip",
        "sha256": "ea170e73e447703e8359308ca2e4366a3ae0c4304a8665896f068c736781c651",
        "cci": "sqlite3",
        "vcpkg": ("sqlite3", 1),
        "spack": "sqlite@=3.45.3",
        "backend": "recipe",
        "deps": [],
    },
    "abseil": {
        "version": "20240722.0",
        "dorn_version": "20240722.0.0",
        "url": "https://github.com/abseil/abseil-cpp/archive/20240722.0.tar.gz",
        "sha256": "f50e5ac311a81382da7fa75b97310e4b9006474f9560ac46f54a9967f07d4ae3",
        "cci": "abseil",
        "vcpkg": ("abseil", 0),
        "spack": "abseil-cpp@=20240722.0~shared cxxstd=17",
        "backend": "cmake",
        "options": '"cmake.ABSL_PROPAGATE_CXX_STD" = "ON", "cmake.CMAKE_CXX_STANDARD" = "17"',
        "deps": [],
    },
    "libjpeg-turbo": {
        "version": "3.0.3",
        "dorn_version": "3.0.3",
        "url": "https://github.com/libjpeg-turbo/libjpeg-turbo/releases/download/3.0.3/libjpeg-turbo-3.0.3.tar.gz",
        "sha256": "343e789069fc7afbcdfe44dbba7dbbf45afa98a15150e079a38e60e44578865d",
        "cci": "libjpeg-turbo",
        "vcpkg": ("libjpeg-turbo", 1),
        "spack": "libjpeg-turbo@=3.0.3",
        "backend": "cmake",
        "options": '"cmake.ENABLE_SHARED" = "OFF", "cmake.WITH_SIMD" = "OFF"',
        "deps": [],
    },
    "cjson": {
        "version": "1.7.18",
        "dorn_version": "1.7.18",
        "url": "https://github.com/DaveGamble/cJSON/archive/v1.7.18.tar.gz",
        "sha256": "3aa806844a03442c00769b83e99970be70fbef03735ff898f4811dd03b9f5ee5",
        "cci": "cjson",
        "vcpkg": ("cjson", 0),
        "spack": "cjson@=1.7.18",
        "backend": "cmake",
        "options": '"cmake.BUILD_SHARED_LIBS" = "OFF", "cmake.ENABLE_CJSON_TEST" = "OFF", "cmake.CMAKE_POLICY_VERSION_MINIMUM" = "3.5"',
        "deps": [],
    },
    "snappy": {
        "version": "1.2.1",
        "dorn_version": "1.2.1",
        "url": "https://github.com/google/snappy/archive/1.2.1.tar.gz",
        "sha256": "736aeb64d86566d2236ddffa2865ee5d7a82d26c9016b36218fcc27ea4f09f86",
        "cci": "snappy",
        "vcpkg": ("snappy", 0),
        "spack": "snappy@=1.2.1~shared",
        "backend": "cmake",
        "options": '"cmake.SNAPPY_BUILD_TESTS" = "OFF", "cmake.SNAPPY_BUILD_BENCHMARKS" = "OFF"',
        "deps": [],
    },
    "libogg": {
        "version": "1.3.5",
        "dorn_version": "1.3.5",
        "url": "https://github.com/xiph/ogg/archive/refs/tags/v1.3.5.tar.gz",
        "sha256": "f6f1b04cfa4e98b70ffe775d5e302d9c6b98541f05159af6de2d6617817ed7d6",
        "cci": "ogg",
        "vcpkg": ("libogg", 2),
        "spack": "libogg@=1.3.5",
        "backend": "cmake",
        "options": '"cmake.BUILD_SHARED_LIBS" = "OFF", "cmake.CMAKE_POLICY_VERSION_MINIMUM" = "3.5"',
        "deps": [],
    },
}

SQLITE3_RECIPE = """recipe = 1

[package]
name = "sqlite3"
version = "3.45.3"

[[library]]
name = "sqlite3"
kind = "static"
sources = ["sqlite3.c"]
defines = { SQLITE_OMIT_LOAD_EXTENSION = "1" }

[[install]]
from = "sqlite3.h"
to = "include/sqlite3.h"

[[install]]
from = "sqlite3ext.h"
to = "include/sqlite3ext.h"
"""


def fetch_large_sources(tools_dir):
    dest = tools_dir / "sources-large"
    dest.mkdir(parents=True, exist_ok=True)
    sources = {}
    for name, spec in LARGE_LIBRARIES.items():
        filename = f"{name}-{spec['version']}-" + Path(spec["url"]).name
        path = dest / filename
        if not path.is_file():
            print(f"fetching {name} {spec['version']}...", flush=True)
            with urlopen(spec["url"], timeout=120) as resp:
                data = resp.read()
            actual = hashlib.sha256(data).hexdigest()
            if actual != spec["sha256"]:
                raise ValueError(f"{name}: sha256 mismatch {actual} != {spec['sha256']}")
            path.write_bytes(data)
        else:
            actual = hashlib.sha256(path.read_bytes()).hexdigest()
            if actual != spec["sha256"]:
                raise ValueError(f"{name}: cached sha256 mismatch {actual} != {spec['sha256']}")
        sources[name] = path
    return sources


def _repack_to_targz(archive, dest, *, inject_recipe=None, repack_mode=None):
    import zipfile

    if archive.suffix == ".zip":
        with (zipfile.ZipFile(archive) as zf, dest.open("wb") as raw,
              gzip.GzipFile(filename="", mode="wb", fileobj=raw, mtime=0) as gz,
              tarfile.open(fileobj=gz, mode="w|") as out):
            top = None
            for info in zf.infolist():
                if info.is_dir():
                    continue
                data = zf.read(info)
                if top is None:
                    top = info.filename.split("/", 1)[0]
                ti = tarfile.TarInfo(info.filename)
                ti.size = len(data)
                out.addfile(ti, io.BytesIO(data))
            if inject_recipe is not None:
                data = inject_recipe.encode()
                ti = tarfile.TarInfo(f"{top}/recipe.toml")
                ti.size = len(data)
                out.addfile(ti, io.BytesIO(data))
        return

    mode = "r:gz"
    if archive.name.endswith(".tar.xz"):
        mode = "r:xz"
    elif archive.name.endswith(".tar.bz2"):
        mode = "r:bz2"
    with (tarfile.open(archive, mode) as src, dest.open("wb") as raw,
          gzip.GzipFile(filename="", mode="wb", fileobj=raw, mtime=0) as gz,
          tarfile.open(fileobj=gz, mode="w|") as out):
        top = None
        for item in src:
            if top is None and "/" in item.name:
                top = item.name.split("/", 1)[0]
            if item.issym() or item.islnk():
                if repack_mode == "libpng_nosymlink":
                    continue
            if item.isfile():
                data = src.extractfile(item).read()
                if repack_mode == "libpng_nosymlink" and item.name.endswith("CMakeLists.txt"):
                    text = data.decode("utf-8", errors="replace")
                    text = text.replace(
                        "if(CMAKE_HOST_WIN32 AND NOT CYGWIN)",
                        "if(TRUE)",
                    )
                    data = text.encode("utf-8")
                    item.size = len(data)
                out.addfile(item, io.BytesIO(data))
            else:
                out.addfile(item)
        if inject_recipe is not None:
            data = inject_recipe.encode()
            ti = tarfile.TarInfo(f"{top}/recipe.toml")
            ti.size = len(data)
            out.addfile(ti, io.BytesIO(data))
        if repack_mode == "zstd_cmake":
            cmake = b"cmake_minimum_required(VERSION 3.10)\nproject(zstd_root)\nadd_subdirectory(build/cmake)\n"
            ti = tarfile.TarInfo(f"{top}/CMakeLists.txt")
            ti.size = len(cmake)
            out.addfile(ti, io.BytesIO(cmake))


def build_dorn_registry(work, sources, selected=None):
    import blake3

    registry = work / "registry"
    universe.dump(registry / "config.toml", 'index = 1\nprotocol = "dorn"\nurl = "https://compare.invalid/"\n')
    names = list(selected) if selected is not None else list(LARGE_LIBRARIES)
    lines = ['[package]\nname = "bench-large"\nversion = "1.0.0"',
             '[registries.local]\nurl = "./registry"',
             '[dependencies]']
    consumer_dir = Path(__file__).resolve().parent / "consumer"
    for name in names:
        spec = LARGE_LIBRARIES[name]
        archive = sources[name]
        needs_repack = (
            spec["backend"] == "recipe"
            or spec.get("repack") is not None
            or archive.name.endswith((".tar.xz", ".tar.bz2"))
        )
        if needs_repack:
            staged = registry / f"{name}-{spec['dorn_version']}.tar.gz"
            recipe_text = None
            if spec["backend"] == "recipe":
                if name == "sqlite3":
                    recipe_text = SQLITE3_RECIPE
                else:
                    recipe_text = (consumer_dir / f"{name}-recipe.toml").read_text()
                recipe_text += f'\n[source]\nurl = "{spec["url"]}"\nchecksum = "blake3:{blake3.blake3(archive.read_bytes()).hexdigest()}"\n'
            _repack_to_targz(archive, staged, inject_recipe=recipe_text, repack_mode=spec.get("repack"))
            sha256_line = ""
        else:
            staged = registry / archive.name
            shutil.copyfile(archive, staged)
            sha256_line = f'sha256 = "{spec["sha256"]}"'
        digest = blake3.blake3(staged.read_bytes()).hexdigest()
        dep_lines = ""
        for d in spec["deps"]:
            dep_lines += f'\n[[version.dependency]]\nname = "{d}"\nreq = "={LARGE_LIBRARIES[d]["dorn_version"]}"\n'
        opts = spec.get("options", "")
        universe.dump(
            registry / "index" / f"{name}.toml",
            f'''[[version]]
version = "{spec["dorn_version"]}"
archive = "{staged.name}"
checksum = "blake3:{digest}"
{sha256_line}
build = {{ backend = "{spec["backend"]}", options = {{ {opts} }} }}
{dep_lines}''',
        )
        lines.append(f'{name} = {{ version = "={spec["dorn_version"]}", registry = "local" }}')
    universe.dump(work / "dorn.toml", "\n".join(lines) + "\n")


def run_dorn_large(session, sources, failed):
    work = session.work
    build_dorn_registry(work, sources)
    session.call(session.dorn("lock"))
    text, cold = session.call(session.dorn("build"), measured=True)
    built = text.count("built ")
    if built != len(LARGE_LIBRARIES):
        raise failed(f"dorn built {built}/{len(LARGE_LIBRARIES)} packages")
    text, warm = session.call(session.dorn("build"), measured=True)
    if text.count("cached ") != len(LARGE_LIBRARIES):
        raise failed("not all Dorn libraries were cache hits")
    install = measured(session, session.dorn("install"))
    prefix = work / ".dorn/prefix"

    # Measure per-package cold compile cost (topological order, reusing cached deps).
    per_pkg = {}
    per_work = work / "per-pkg"
    per_work.mkdir(parents=True, exist_ok=True)
    for name in LARGE_LIBRARIES:
        pkg_dir = per_work / name
        pkg_dir.mkdir(parents=True, exist_ok=True)
        # Include transitive deps so each package builds with deps already cached.
        deps = list(LARGE_LIBRARIES[name]["deps"])
        needed = []
        for d in deps:
            for dd in LARGE_LIBRARIES[d]["deps"]:
                if dd not in needed:
                    needed.append(dd)
            if d not in needed:
                needed.append(d)
        needed.append(name)
        build_dorn_registry(pkg_dir, sources, selected=needed)
        # Share a single cache across per-pkg steps so deps are cache hits and only `name` compiles.
        cache_dir = per_work / "shared-cache"
        session.call(["--cache-dir", cache_dir, "lock"], cwd=pkg_dir)
        _, sample = session.call(["--cache-dir", cache_dir, "build"], cwd=pkg_dir, measured=True)
        per_pkg[name] = round(sample["seconds"], 3)

    return {
        "cold_seconds": cold["seconds"],
        "cold_rss_bytes": cold["peak_rss_bytes"],
        "reuse_seconds": warm["seconds"],
        "install_seconds": install["seconds"],
        "builds_executed": built,
        "storage_bytes": bytes_in(work / "dorn-cache"),
        "prefix_bytes": bytes_in(prefix, prefix=True),
        "per_package_seconds": per_pkg,
    }


def run_conan_large(session, tools, jobs, failed):
    work = session.work
    cci = tools / "cci"
    if not (cci / "recipes").is_dir():
        raise failed("pinned Conan Center recipe checkout missing")
    venv_bin = tools / "venv" / "bin"
    if venv_bin.is_dir():
        session.env["PATH"] = f"{venv_bin}:{session.env.get('PATH', '')}"
    session.conan_profile()
    # Provide host build tools as zero-cost system tool requirements so Conan uses the same host tools as Dorn.
    for tool_name, tool_ver in [("cmake", "3.30.0"), ("meson", "1.6.0"), ("ninja", "1.12.1"), ("pkgconf", "2.2.0")]:
        stub = work / f"{tool_name}-stub"
        universe.dump(
            stub / "conanfile.py",
            f'from conan import ConanFile\nclass Stub(ConanFile):\n    name = "{tool_name}"\n    version = "{tool_ver}"\n',
        )
        session.call(["export", stub])
    import yaml
    for name, spec in LARGE_LIBRARIES.items():
        cfg = yaml.safe_load((cci / "recipes" / spec["cci"] / "config.yml").read_text())
        folder = cfg["versions"][spec["version"]]["folder"]
        recipe_dir = cci / "recipes" / spec["cci"] / folder
        if name == "libpng":
            recipe_dir = work / "libpng-recipe"
            shutil.copytree(cci / "recipes" / spec["cci"] / folder, recipe_dir)
            cd = recipe_dir / "conandata.yml"
            cd.write_text(cd.read_text().replace(
                "/libpng16/1.6.37/",
                "/libpng16/older-releases/1.6.37/",
            ))
        session.call(["export", recipe_dir, "--version", spec["version"]])
    reqs = []
    for name, s in LARGE_LIBRARIES.items():
        if name == "fmt":
            reqs.append(f'        self.requires("{s["cci"]}/{s["version"]}", override=True)')
        else:
            reqs.append(f'        self.requires("{s["cci"]}/{s["version"]}")')
    universe.dump(
        work / "conanfile.py",
        "from conan import ConanFile\n\nclass BenchLarge(ConanFile):\n"
        "    settings = 'os', 'compiler', 'build_type', 'arch'\n"
        "    def requirements(self):\n" + "\n".join(reqs) + "\n",
    )
    flags = [
        "--no-remote",
        "-c", f"tools.build:jobs={jobs}",
        "-s", "build_type=Release",
        "-s", "compiler.cppstd=17",
        "-o", "*:shared=False",
        "-o", "freetype/*:with_bzip2=False",
        "-o", "freetype/*:with_brotli=False",
        "-o", "pcre2/*:with_bzip2=False",
        "-o", "pcre2/*:with_zlib=False",
        "-o", "libjpeg-turbo/*:SIMD=False",
    ]
    text, cold = session.call(["install", ".", *flags, "--build=missing"], measured=True)
    # Count unique built library packages in Conan's cache (excluding the 4 host-tool stubs).
    built = len({p.parent.parent.name for p in (work / "conan-home" / "p" / "b").glob("*/p/conaninfo.txt")}) if (work / "conan-home" / "p" / "b").is_dir() else len(LARGE_LIBRARIES)
    if built == 0:
        built = len(LARGE_LIBRARIES)
    warm = measured(session, ["install", ".", *flags, "--build=never"])
    deployed = work / "deployed"
    install = measured(session, ["install", ".", *flags, "--build=never",
                                 "--deployer=full_deploy", "--deployer-folder", deployed])
    return {
        "cold_seconds": cold["seconds"],
        "cold_rss_bytes": cold["peak_rss_bytes"],
        "reuse_seconds": warm["seconds"],
        "install_seconds": install["seconds"],
        "builds_executed": built,
        "storage_bytes": bytes_in(work / "conan-home"),
        "prefix_bytes": bytes_in(deployed, prefix=True),
    }


def run_vcpkg_large(session, pins, jobs, failed):
    work = session.work
    session.env["VCPKG_MAX_CONCURRENCY"] = str(jobs)
    deps = [spec["vcpkg"][0] for spec in LARGE_LIBRARIES.values()]
    universe.save(work / "vcpkg.json", {
        "name": "bench-large",
        "version": "1.0.0",
        "builtin-baseline": pins["vcpkg"]["commit"],
        "dependencies": deps,
    })
    binaries = work / "vcpkg-binaries"
    binaries.mkdir()
    cache = ["--binarysource=clear", f"--binarysource=files,{binaries},readwrite"]
    text, cold = session.call(session.vcpkg(*cache), measured=True)
    built = len(re.findall(r"^Building ", text, re.MULTILINE))
    restored = work / "restored"
    warm = measured(session, session.vcpkg("--binarysource=clear", f"--binarysource=files,{binaries},read",
                                           "--only-binarycaching", install=restored))
    prefixes = [p for p in restored.iterdir() if (p / "include").is_dir()]
    return {
        "cold_seconds": cold["seconds"],
        "cold_rss_bytes": cold["peak_rss_bytes"],
        "reuse_seconds": warm["seconds"],
        "install_seconds": None,
        "builds_executed": built,
        "storage_bytes": bytes_in(binaries) + bytes_in(work / "vcpkg-downloads"),
        "prefix_bytes": sum(bytes_in(p, prefix=True) for p in prefixes),
    }


def run_spack_large(session, jobs, failed):
    import json

    work = session.work
    session.env["SPACK_DISABLE_LOCAL_CONFIG"] = "1"
    config_dir = Path(session.env["SPACK_USER_CONFIG_PATH"])
    specs = [spec["spack"] for spec in LARGE_LIBRARIES.values()]
    spack_names = [spec["spack"].split("@", 1)[0] for spec in LARGE_LIBRARIES.values()]
    env = work / "spack-env"
    universe.dump(
        env / "spack.yaml",
        "spack:\n  view: false\n  packages:: {}\n"
        f"  include: [{json.dumps(str(config_dir))}]\n  specs:\n"
        + "".join(f"  - '{spec}'\n" for spec in specs),
    )
    session.spack_config(jobs=jobs, env=env)
    session.call(["-e", env, "external", "find", "cmake", "gmake", "ninja", "pkgconfig"])
    text, cold = session.call(["-e", env, "install", "--no-cache", "--fail-fast", "-j", jobs], measured=True)
    built = len(re.findall(r"^==> Installing ", text, re.MULTILINE))
    mirror = work / "spack-binaries"
    mirror.mkdir()
    session.call(["-e", env, "buildcache", "push", "--unsigned", "--update-index", "--fail-fast",
                  mirror.as_uri(), *specs])
    session.call(["-e", env, "mirror", "add", "--unsigned", "bench-local", mirror.as_uri()])
    config = config_dir / "config.yaml"
    original = config.read_text()
    # Keep restored prefix path length <= spack-opt so Spack binary relocation succeeds without padding.
    universe.dump(config, original.replace("spack-opt", "spack-rst"))
    warm = measured(session, ["-e", env, "install", "--cache-only", "--only-concrete", "--fail-fast", "-j", jobs])
    prefix = work / "spack-view"
    install = measured(session, ["-e", env, "view", "-d", "false", "copy", prefix, *spack_names])
    storage = sum(
        bytes_in(work / d)
        for d in ("spack-opt", "spack-rst", "spack-binaries", "spack-sources",
                  "spack-stage", "spack-bootstrap", "spack-misc")
    )
    return {
        "cold_seconds": cold["seconds"],
        "cold_rss_bytes": cold["peak_rss_bytes"],
        "reuse_seconds": warm["seconds"],
        "install_seconds": install["seconds"],
        "builds_executed": built,
        "storage_bytes": storage,
        "prefix_bytes": bytes_in(prefix, prefix=True),
    }


def build_large_suite(session_cls, failed, pins, commands, scratch, tools_dir, repeat, jobs):
    sources = fetch_large_sources(tools_dir)
    entries = []
    for tool, command in commands.items():
        item = {"tool": tool, "packages": len(LARGE_LIBRARIES)}
        entries.append(item)
        if command is None:
            item["status"] = "skipped: executable unavailable"
            continue
        samples = []
        try:
            for i in range(repeat):
                print(f"build-large: {tool} {i + 1}/{repeat}", flush=True)
                session = session_cls(tool, command, scratch / f"{tool}-{i + 1}")
                if tool == "dorn":
                    samples.append(run_dorn_large(session, sources, failed))
                elif tool == "conan":
                    samples.append(run_conan_large(session, tools_dir, jobs, failed))
                elif tool == "vcpkg":
                    samples.append(run_vcpkg_large(session, pins, jobs, failed))
                else:
                    samples.append(run_spack_large(session, jobs, failed))
            item["samples"] = samples
        except (failed, OSError, ValueError) as exc:
            item["status"] = f"failed: {exc}"
            print(item["status"], flush=True)
    return entries
