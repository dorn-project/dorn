"""Project immutable vcpkg and Spack metadata without running port/recipe code."""

import ast
from collections import Counter
from hashlib import sha256
import json
import re
import subprocess

from bench.compare.run import PINS
from bench.solver.universe import version


def checksum(obj):
    return sha256(json.dumps(obj, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


class Checkout:
    def __init__(self, path, kind):
        self.path = path
        self.commit = PINS[kind]["commit"]
        if self.git("rev-parse", "HEAD").strip().decode() != self.commit:
            raise ValueError(f"{kind}: checkout must be pinned to {self.commit}")
        self.inputs = {}

    def git(self, *args):
        return subprocess.check_output(["git", "--no-lazy-fetch", "-C", self.path, *args],
                                       stderr=subprocess.PIPE)

    def files(self, path, suffix):
        return [name for name in self.git("ls-tree", "-rz", "--name-only", self.commit, path)
                .decode().split("\0") if name.endswith(suffix)]

    def read(self, ref):
        data = self.git("show", ref)
        self.inputs[ref] = sha256(data).hexdigest()
        return data


def vcpkg(repo, limit, releases, audit, seeds=None):
    all_paths = {p.rsplit("/", 1)[1][:-5]: p for p in repo.files("versions", ".json")
                 if "/" in p.removeprefix("versions/")}
    if seeds is None:
        # Evenly spaced names avoid a sample dominated by one alphabetical namespace.
        chosen = sample(sorted(all_paths.values()), limit)
    else:
        chosen = [all_paths[name] for name in seeds if name in all_paths]
    packages = {}
    queue = list(chosen)
    seen = set(queue)
    while queue and len(packages) < limit:
        path = queue.pop(0)
        name = path.rsplit("/", 1)[1][:-5]
        entries = json.loads(repo.read(f"{repo.commit}:{path}"))["versions"][:releases]
        records = []
        for entry in reversed(entries):
            tree = entry["git-tree"]
            try:
                metadata = json.loads(repo.read(f"{tree}:vcpkg.json"))
            except subprocess.CalledProcessError:
                try:
                    repo.git("cat-file", "-t", tree)
                except subprocess.CalledProcessError:
                    # A pinned DB can reference deleted historical trees not in fetched ancestry.
                    audit["missing_historical_tree"] += 1
                else:
                    audit["no_manifest"] += 1
                continue
            raw = next(v for k, v in entry.items() if k.startswith("version"))
            revision = entry.get("port-version", 0)
            deps = []
            audit["optional_features_omitted"] += len(metadata.get("features", {}))
            for dep in metadata.get("dependencies", []):
                dep = {"name": dep} if isinstance(dep, str) else dep
                if dep.get("platform") or dep.get("host"):
                    audit["conditional_or_host_omitted"] += 1
                    continue
                child = dep["name"]
                deps.append((child, dep.get("version>=")))
                if seeds is not None and child in all_paths and all_paths[child] not in seen:
                    seen.add(all_paths[child])
                    queue.append(all_paths[child])
            records.append((f"{raw}#{revision}" if revision else raw, deps))
        if records:
            packages[name] = records
    return packages


def sample(items, limit):
    return [items[i * len(items) // limit] for i in range(limit)] if len(items) > limit else items


def spack_version(value):
    # Numeric and letter subparts follow the repository's ordinary release ordering.
    return tuple((1, int(part)) if part.isdigit() else (0, part.lower())
                 for part in re.findall(r"\d+|[a-zA-Z]+", value))


def selector(value, spec):
    if not spec:
        return True
    key = spack_version(value)
    if ":" in spec:
        lo, hi = spec.split(":")
        low = spack_version(lo)
        high = spack_version(hi)
        return (not lo or low <= key) and (not hi or key[:len(high)] <= high)
    if spec.startswith("="):
        return key == spack_version(spec[1:])
    prefix = spack_version(spec)
    return key[:len(prefix)] == prefix


SELECTOR = r"=?[0-9][a-zA-Z0-9._-]*|[0-9a-zA-Z._-]*:[0-9a-zA-Z._-]*"
DEPENDENCY = re.compile(rf"([a-z0-9][a-z0-9-]*)(?:@({SELECTOR}))?")


def literal(node):
    return node.value if isinstance(node, ast.Constant) and isinstance(node.value, str) else None


def recipe(data, releases, audit):
    versions = set()
    dependencies = []
    for cls in ast.parse(data).body:
        if not isinstance(cls, ast.ClassDef):
            continue
        for stmt in cls.body:
            if not isinstance(stmt, ast.Expr) or not isinstance(stmt.value, ast.Call):
                continue
            call = stmt.value
            if not isinstance(call.func, ast.Name) or not call.args:
                continue
            value = literal(call.args[0])
            if call.func.id == "version" and value and re.fullmatch(r"[0-9][\w.-]*", value):
                versions.add(value)
            if call.func.id != "depends_on":
                continue
            match = DEPENDENCY.fullmatch(value or "")
            when = next((literal(k.value) or "?" for k in call.keywords if k.arg == "when"), "")
            if not match or (when and not re.fullmatch(rf"@(?:{SELECTOR})", when)):
                audit["complex_selector_omitted"] += 1
                continue
            dependencies.append((*match.groups(), when.removeprefix("@")))
    return [(v, [(name, spec) for name, spec, condition in dependencies if selector(v, condition)])
            for v in sorted(versions, key=lambda v: (spack_version(v), v))[-releases:]]


CONAN_REQ = re.compile(r"([a-z0-9][a-z0-9._+-]*)/(.+)")
CONAN_VER = re.compile(r"^[0-9][0-9a-zA-Z.-]*$")


def _conan_versions(text):
    versions = {}
    current = None
    for raw in text.splitlines():
        line = raw.split("#", 1)[0].rstrip()
        if not line.strip() or line.strip() == "versions:":
            continue
        indent = len(line) - len(line.lstrip())
        stripped = line.strip()
        if indent == 2 and stripped.endswith(":"):
            current = stripped[:-1].strip().strip('"').strip("'")
        elif indent >= 4 and current and stripped.startswith("folder:"):
            folder = stripped.split(":", 1)[1].strip().strip('"').strip("'")
            if CONAN_VER.fullmatch(current):
                versions[current] = folder
    return versions


def _conan_requires(data, audit):
    deps = []
    try:
        tree = ast.parse(data)
    except SyntaxError:
        audit["syntax_error"] += 1
        return deps
    for node in ast.walk(tree):
        if not isinstance(node, ast.Call) or not isinstance(node.func, ast.Attribute):
            continue
        if node.func.attr != "requires" or not node.args:
            continue
        ref = literal(node.args[0])
        if not ref or "/" not in ref:
            continue
        match = CONAN_REQ.fullmatch(ref.strip())
        if not match:
            continue
        child, req = match.groups()
        deps.append((child.replace("_", "-").lower(), req.strip()))
    return deps


def _conan_eligible(versions_only, req, audit):
    if req.startswith("[") and req.endswith("]"):
        parts = [p.strip() for p in req[1:-1].replace(",", " ").split() if p.strip()]
    else:
        # ConanCenter single-version pins in optional branches often drift across
        # recipes (e.g., icu/73.2 vs 74.1 vs 75.1); treat as a lower bound so the
        # extracted multi-package graph remains satisfiable while preserving all
        # explicit `[...]` upper-bounded ranges.
        audit["exact_pin_as_lower_bound"] += 1
        parts = [f">={req}"]
    eligible = []
    for j, v in enumerate(versions_only, 1):
        vk = spack_version(v)
        ok = True
        for p in parts:
            if p.startswith(">="):
                ok = ok and vk >= spack_version(p[2:])
            elif p.startswith(">"):
                ok = ok and vk > spack_version(p[1:])
            elif p.startswith("<="):
                ok = ok and vk <= spack_version(p[2:])
            elif p.startswith("<"):
                ok = ok and vk < spack_version(p[1:])
            elif p.startswith(("^", "~")):
                base = spack_version(p[1:])
                ok = ok and vk >= base and vk[:1] == base[:1]
            elif p == "*":
                continue
            else:
                ok = ok and vk == spack_version(p)
        if ok:
            eligible.append(j)
    return eligible


def conan_center(repo, limit, releases, audit, seeds=None):
    all_configs = {}
    for path in repo.files("recipes", "/config.yml"):
        parts = path.split("/")
        if len(parts) == 3:
            all_configs[parts[1].replace("_", "-").lower()] = (parts[1], path)
    if seeds is None:
        chosen = sample(sorted(all_configs), limit)
    else:
        chosen = [s.replace("_", "-").lower() for s in seeds if s.replace("_", "-").lower() in all_configs]
    packages = {}
    queue = list(chosen)
    seen = set(queue)
    while queue and len(packages) < limit:
        norm = queue.pop(0)
        raw_name, cfg_path = all_configs[norm]
        vers_map = _conan_versions(repo.read(f"{repo.commit}:{cfg_path}").decode("utf-8", errors="replace"))
        if not vers_map:
            audit["no_literal_numeric_release"] += 1
            continue
        sorted_vers = sorted(vers_map, key=lambda v: (spack_version(v), v))[-releases:]
        folder_cache = {}
        records = []
        for v in sorted_vers:
            folder = vers_map[v]
            if folder not in folder_cache:
                try:
                    recipe_bytes = repo.read(f"{repo.commit}:recipes/{raw_name}/{folder}/conanfile.py")
                    folder_cache[folder] = _conan_requires(recipe_bytes, audit)
                except subprocess.CalledProcessError:
                    folder_cache[folder] = []
            deps = folder_cache[folder]
            if seeds is not None:
                for child, _ in deps:
                    if child in all_configs and child not in seen:
                        seen.add(child)
                        queue.append(child)
            records.append((v, deps))
        if records:
            packages[norm] = records
    return packages


def spack(repo, limit, releases, audit, seeds=None):
    paths = repo.files("var/spack/repos/builtin/packages", "/package.py")
    packages = {}
    for path in sample(paths, limit):
        records = recipe(repo.read(f"{repo.commit}:{path}"), releases, audit)
        if records:
            packages[path.split("/")[-2]] = records
        else:
            audit["no_literal_numeric_release"] += 1
    return packages


def project(raw, kind, audit):
    packages = {}
    for name, records in raw.items():
        versions = {}
        for i, (_, dependencies) in enumerate(records, 1):
            deps = {}
            for child, req in dependencies:
                if child not in raw:
                    audit["outside_sample_or_virtual"] += 1
                    continue
                versions_only = [v for v, _ in raw[child]]
                if kind == "vcpkg":
                    if req and req not in versions_only:
                        audit["minimum_outside_sample"] += 1
                        continue
                    lo, hi = (1 + versions_only.index(req) if req else 1), None
                elif kind == "conan_center_index":
                    if req:
                        eligible = _conan_eligible(versions_only, req, audit)
                        if not eligible or eligible != list(range(eligible[0], eligible[-1] + 1)):
                            audit["unrepresentable_range"] += 1
                            continue
                        lo = eligible[0]
                        hi = eligible[-1] if eligible[-1] < len(versions_only) else None
                    else:
                        lo, hi = 1, None
                elif req:
                    eligible = [j for j, v in enumerate(versions_only, 1) if selector(v, req)]
                    if not eligible or eligible != list(range(eligible[0], eligible[-1] + 1)):
                        audit["unrepresentable_range"] += 1
                        continue
                    lo, hi = eligible[0], eligible[-1]
                else:
                    lo, hi = 1, None
                old_lo, old_hi = deps.get(child, (1, None))
                upper = min(h for h in (hi, old_hi, len(versions_only)) if h is not None)
                if max(lo, old_lo) > upper:
                    audit["empty_intersection_omitted"] += 1
                    continue
                deps[child] = max(lo, old_lo), upper if hi or old_hi else None
            versions[version(i)] = {child: [version(lo), version(hi) if hi else None]
                                    for child, (lo, hi) in sorted(deps.items())}
        packages[name] = versions

    # Remove DFS back edges from the union of release-specific graphs so that
    # the same projection can also be consumed by the build planner.
    edges = {name: sorted({child for deps in versions.values() for child in deps})
             for name, versions in packages.items()}
    done, active = set(), set()
    for name in packages:
        if name in done:
            continue
        stack = [(name, iter(edges[name]))]
        active.add(name)
        while stack:
            parent, children = stack[-1]
            child = next(children, None)
            if child is None:
                stack.pop()
                active.remove(parent)
                done.add(parent)
            elif child in active:
                for deps in packages[parent].values():
                    audit["cycle_edge_omitted"] += child in deps
                    deps.pop(child, None)
            elif child not in done:
                active.add(child)
                stack.append((child, iter(edges[child])))
    return packages


def extract(path, kind, limit, releases=8, seeds=None):
    repo = Checkout(path, kind)
    audit = Counter()
    raw = {"vcpkg": vcpkg, "spack": spack, "conan_center_index": conan_center}[kind](
        repo, limit, releases, audit, seeds=seeds
    )
    packages = {
        f"port-{re.sub(r'[^a-z0-9-]+', '-', name.lower())}": {
            v: {f"port-{re.sub(r'[^a-z0-9-]+', '-', child.lower())}": req for child, req in deps.items()}
            for v, deps in versions.items()
        }
        for name, versions in project(raw, kind, audit).items()
    }
    bounded = any(
        hi is not None
        for versions in packages.values()
        for deps in versions.values()
        for _, hi in deps.values()
    )
    # The comparison model charges all packages, independent of release selection.
    roots = dict.fromkeys(packages, [version(1), None])
    return dict(family=kind, size=len(packages), bounded=bounded, packages=packages, roots=roots,
                provenance=dict(commit=repo.commit, input_sha256=checksum(repo.inputs),
                                extraction_sha256=checksum(raw), input_files=len(repo.inputs),
                                omissions=dict(audit)))
