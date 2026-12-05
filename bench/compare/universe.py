"""Generate one small, deterministic dependency model and project it onto each tool."""

import json
import random


SIZES = {"small": (8, 3), "medium": (24, 5), "large": (64, 8)}
SCALING_SIZES = {"250": (250, 8), "1000": (1000, 8), "4000": (4000, 8)}
ROOT = "bench-root"
FAMILIES = ("chain", "diamonds", "hubs", "modular", "conflicts")


def version(i):
    return f"{i}.0.0"


def dump(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")


def save(path, data):
    dump(path, json.dumps(data, indent=2) + "\n")


def generate(size, seed, bounded):
    n, m = (SIZES | SCALING_SIZES)[size]
    rng = random.Random(seed)
    names = [f"bench-lib{i:03d}" for i in range(n)]
    packages = {}
    for i, name in enumerate(names):
        packages[name] = {}
        for v in range(1, m + 1):
            deps = {}
            if i + 1 < n:
                deps[names[i + 1]] = [version(1 + rng.randrange(v)), None]
            if i + 2 < n:
                # Diamond joins have version-dependent minimums.
                deps[names[rng.randrange(i + 2, n)]] = [version(1 + rng.randrange(v)), None]
            if i == 0 and v == m:
                deps[names[-1]] = [version(m), None]
            packages[name][version(v)] = deps
    roots = {names[0]: [version(1), None], names[-1]: [version(1), version(m - 1) if bounded else None]}
    return {"seed": seed, "size": size, "bounded": bounded, "roots": roots, "packages": packages}


def structured(family, size, seed, releases=8):
    if family not in FAMILIES or not 1 <= size <= 4000 or releases < 2:
        raise ValueError("invalid family, package count or release count")
    rng = random.Random(f"{seed}:{family}:{size}")
    names = [f"bench-lib{i:04d}" for i in range(size)]
    incoming = set()
    packages = {}
    for i, name in enumerate(names):
        tail = range(i + 1, size)
        if family == "chain":
            children = tail[:1]
        elif family == "diamonds":
            # Two independent branches in each motif converge on a shared leaf.
            children = (tail[:2] if i % 4 == 0 else
                        [min(size - 1, i - i % 4 + 3)] if i % 4 in (1, 2) and tail else [])
        elif family == "hubs":
            # Zipf-like popularity, highest at the end of the topological order.
            children = {size - 1 - min(len(tail) - 1, int(1 / (1 - rng.random())) - 1)
                        for _ in range(4)} if tail else []
        elif family == "modular":
            children = list(tail[:min(4, 31 - i % 32)])
            if i % 256 == 30 and i + 2 < size:
                children.append(i + 2)
        else:
            children = rng.sample(tail, min(len(tail), 10))
        incoming.update(children)
        versions = {}
        for v in range(1, releases + 1):
            deps = {}
            for child in sorted(children):
                if family == "conflicts":
                    lo = rng.randint(1, v)
                    hi = rng.randint(lo, min(releases, lo + 2))
                else:
                    lo, hi = rng.randint(1, v), None
                deps[names[child]] = [version(lo), version(hi) if hi else None]
            versions[version(v)] = deps
        packages[name] = versions
    roots = {name: [version(1), None] for i, name in enumerate(names) if i not in incoming}
    return dict(seed=seed, size=size, family=family, roots=roots, packages=packages)


def dorn(work, universe, target):
    registry = work / "registry"
    dump(registry / "config.toml", 'index = 1\nprotocol = "dorn"\nurl = "https://bench.invalid/"\n')

    def req(bounds):
        lo, hi = bounds
        return f">={lo}, <={hi}" if hi else f">={lo}"

    for name, versions in universe["packages"].items():
        lines = []
        for v, deps in versions.items():
            lines.extend(["[[version]]", f'version = "{v}"', f'checksum = "blake3:{"0" * 64}"',
                          f'archive = "{name}-{v}.tar.gz"'])
            for dep, bounds in deps.items():
                lines.extend(["[[version.dependency]]", f'name = "{dep}"', f'req = "{req(bounds)}"'])
        dump(registry / f"index/{name}.toml", "\n".join(lines) + "\n")
    lines = [f'[package]\nname = "{ROOT}"\nversion = "1.0.0"\ntargets = ["{target}"]',
             '[registries.bench]\nurl = "./registry"', '[dependencies]']
    for dep, bounds in universe["roots"].items():
        lines.append(f'{dep} = {{ version = "{req(bounds)}", registry = "bench" }}')
    dump(work / "dorn.toml", "\n".join(lines) + "\n")


def conan(work, universe):
    def recipe(deps):
        lines = ["from conan import ConanFile", "", "class Recipe(ConanFile):", "    def requirements(self):"]
        for dep, (lo, hi) in deps.items():
            constraint = f">={lo} <={hi}" if hi else f">={lo}"
            lines.append(f"        self.requires({f'{dep}/[{constraint}]'!r})")
        if not deps:
            lines.append("        pass")
        return "\n".join(lines) + "\n"

    for name, versions in universe["packages"].items():
        for v, deps in versions.items():
            dump(work / f"recipes/{name}/{v}/conanfile.py", recipe(deps))
    dump(work / "conanfile.py", recipe(universe["roots"]))


def vcpkg(work, universe):
    if universe["bounded"]:
        raise ValueError("vcpkg cannot express upper version bounds on dependencies")

    def dependencies(spec):
        return [{"name": name, "version>=": bounds[0]} for name, bounds in spec.items()]

    default = {}
    for name, versions in universe["packages"].items():
        entries = []
        default[name] = {"baseline": next(iter(versions)), "port-version": 0}
        for v, deps in reversed(list(versions.items())):
            path = f"ports/{name}/{v}"
            save(work / "registry" / path / "vcpkg.json", {
                "name": name, "version-semver": v, "dependencies": dependencies(deps)
            })
            dump(work / "registry" / path / "portfile.cmake", "# Resolution-only fixture\n")
            entries.append({"version-semver": v, "port-version": 0, "path": f"$/{path}"})
        save(work / f"registry/versions/{name[0]}-/{name}.json", {"versions": entries})
    save(work / "registry/versions/baseline.json", {"default": default})
    save(work / "vcpkg-configuration.json", {
        "default-registry": {"kind": "filesystem", "path": "registry"}
    })
    save(work / "vcpkg.json", {"name": ROOT, "version": "1.0.0",
                             "dependencies": dependencies(universe["roots"])})


def spack(work, universe, *, cache_markers=False):
    def recipe(name, versions, variants=False):
        cls = "".join(part.capitalize() for part in name.split("-"))
        lines = ["from spack.package import *", "", f"class {cls}(Package):",
                 '    url = "https://bench.invalid/archive-1.0.0.tar.gz"']
        for v in reversed(versions):
            lines.append(f'    version("{v}", sha256="{"0" * 64}")')
        if variants:
            lines.append('    variant("tuned", default=False, description="Synthetic build variant")')
        for v, deps in versions.items():
            for dep, (lo, hi) in deps.items():
                lines.append(f'    depends_on("{dep}@{lo}:{hi or ""}", when="@={v}")')
            if variants and name in universe["packages"]:
                for flag in ("~tuned", "+tuned"):
                    lines.append(f'    depends_on("{name}-cache@={v}{flag}", when="@={v}{flag}")')
        dump(work / f"repo/packages/{name}/package.py", "\n".join(lines) + "\n")

    dump(work / "repo/repo.yaml", "repo:\n  namespace: benchcompare\n")
    for name, versions in universe["packages"].items():
        recipe(name, versions, variants=cache_markers)
        if cache_markers:
            recipe(f"{name}-cache", dict.fromkeys(versions, {}), variants=True)
    recipe(ROOT, {"1.0.0": universe["roots"]})
