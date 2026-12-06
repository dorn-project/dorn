"""Git-registry cold-clone, incremental-sync, and offline-lock benchmarks against dorn-project/registry."""

import json
import os
import shutil
import subprocess
from pathlib import Path

from bench.compare.build import bytes_in
from bench.solver import universe


def _snapshot_commits(registry_repo):
    out = subprocess.check_output(
        ["git", "-C", str(registry_repo), "log", "--format=%H", "--", "git-index/v1/manifest.json"],
        text=True,
    ).splitlines()
    valid = []
    for sha in (line.strip() for line in out if line.strip()):
        raw = subprocess.check_output(
            ["git", "-C", str(registry_repo), "show", f"{sha}:git-index/v1/manifest.json"],
            text=True,
        )
        data = json.loads(raw)
        if set(data).issubset({"schema", "registry", "packages"}):
            valid.append(sha)
            if len(valid) == 2:
                break
    return valid


def _index_package_count(registry_repo, commit):
    raw = subprocess.check_output(
        ["git", "-C", str(registry_repo), "show", f"{commit}:git-index/v1/manifest.json"],
        text=True,
    )
    data = json.loads(raw)
    if isinstance(data.get("packages"), dict):
        return len(data["packages"])
    tree = subprocess.check_output(
        ["git", "-C", str(registry_repo), "ls-tree", "--name-only", f"{commit}:git-index/v1/packages"],
        text=True,
    ).splitlines()
    return sum(1 for name in tree if name.endswith(".json"))


def _make_subset_commit(mirror, base_commit, keep_count, must_keep=()):
    """Build a synthetic prior unsigned snapshot in `mirror` when only one real unsigned commit exists."""
    raw = subprocess.check_output(
        ["git", "-C", str(mirror), "show", f"{base_commit}:git-index/v1/manifest.json"],
        text=True,
    )
    data = json.loads(raw)
    all_pkgs = data["packages"]
    required = set(must_keep) & set(all_pkgs)
    ordered = sorted(required) + [k for k in sorted(all_pkgs) if k not in required]
    kept = {k: all_pkgs[k] for k in sorted(ordered[:keep_count])}
    data["packages"] = kept
    manifest_bytes = (json.dumps(data, sort_keys=True, separators=(",", ":"), ensure_ascii=False) + "\n").encode()
    manifest_oid = subprocess.check_output(
        ["git", "-C", str(mirror), "hash-object", "-w", "--stdin"],
        input=manifest_bytes,
    ).decode().strip()
    pkg_entries = subprocess.check_output(
        ["git", "-C", str(mirror), "ls-tree", f"{base_commit}:git-index/v1/packages"],
        text=True,
    ).splitlines()
    kept_entries = [
        line for line in pkg_entries
        if line.split("\t", 1)[1].removesuffix(".json") in kept
    ]
    pkgs_tree = subprocess.check_output(
        ["git", "-C", str(mirror), "mktree"],
        input="\n".join(kept_entries) + "\n",
        text=True,
    ).strip()
    v1_tree = subprocess.check_output(
        ["git", "-C", str(mirror), "mktree"],
        input=f"100644 blob {manifest_oid}\tmanifest.json\n040000 tree {pkgs_tree}\tpackages\n",
        text=True,
    ).strip()
    index_tree = subprocess.check_output(
        ["git", "-C", str(mirror), "mktree"],
        input=f"040000 tree {v1_tree}\tv1\n",
        text=True,
    ).strip()
    root_entries = subprocess.check_output(
        ["git", "-C", str(mirror), "ls-tree", base_commit],
        text=True,
    ).splitlines()
    rebuilt_root = []
    for line in root_entries:
        name = line.split("\t", 1)[1]
        if name == "git-index":
            rebuilt_root.append(f"040000 tree {index_tree}\tgit-index")
        elif name == "packages":
            sidecar_entries = subprocess.check_output(
                ["git", "-C", str(mirror), "ls-tree", f"{base_commit}:packages"],
                text=True,
            ).splitlines()
            kept_sidecars = [s for s in sidecar_entries if s.split("\t", 1)[1] in kept]
            sidecars_tree = subprocess.check_output(
                ["git", "-C", str(mirror), "mktree"],
                input="\n".join(kept_sidecars) + "\n",
                text=True,
            ).strip()
            rebuilt_root.append(f"040000 tree {sidecars_tree}\tpackages")
        else:
            rebuilt_root.append(line)
    root_tree = subprocess.check_output(
        ["git", "-C", str(mirror), "mktree"],
        input="\n".join(rebuilt_root) + "\n",
        text=True,
    ).strip()
    env = {
        **os.environ,
        "GIT_AUTHOR_NAME": "Dorn Bench",
        "GIT_AUTHOR_EMAIL": "bench@dorn.invalid",
        "GIT_COMMITTER_NAME": "Dorn Bench",
        "GIT_COMMITTER_EMAIL": "bench@dorn.invalid",
    }
    commit_oid = subprocess.check_output(
        ["git", "-C", str(mirror), "commit-tree", root_tree, "-m", "synthetic prior snapshot"],
        text=True,
        env=env,
    ).strip()
    return commit_oid, len(kept)


SINGLE_ROOT = ["continuable"]
TWENTY_ROOTS = [
    "continuable", "daw-utf-range", "libdvdread", "ltla-subpar",
    "matajoh-libnpy", "ms-ifc-sdk", "neko-event", "osmanip",
    "abcmake", "absent", "advobfuscator", "air-ctl",
    "aixlog", "ampl-asl", "anax", "annoy",
    "anyxx", "apache-datasketches", "args", "asyncplusplus",
]


def _git(repo, *args):
    subprocess.run(["git", "-C", str(repo), *args], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)


def _make_bare_mirror(src_repo, dest, commit):
    if dest.exists():
        shutil.rmtree(dest)
    subprocess.run(
        ["git", "clone", "--bare", "--quiet", str(src_repo), str(dest)],
        check=True,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
    )
    full = subprocess.check_output(["git", "-C", str(src_repo), "rev-parse", commit], text=True).strip()
    _git(dest, "update-ref", "refs/heads/main", full)
    _git(dest, "symbolic-ref", "HEAD", "refs/heads/main")
    _git(dest, "config", "uploadpack.allowFilter", "true")
    _git(dest, "config", "uploadpack.allowAnySHA1InWant", "true")
    return full


def _write_manifest(work, mirror, deps):
    lines = [
        '[package]',
        'name = "bench-git-registry"',
        'version = "1.0.0"',
        'targets = ["x86_64-linux-gnu"]',
        '',
        '[registries.default]',
        'protocol = "git"',
        'url = "https://github.com/dorn-project/registry"',
        f'index = "{mirror.resolve().as_uri()}"',
        '',
        '[dependencies]',
    ]
    for dep in deps:
        lines.append(f'"{dep}" = "*"')
    universe.dump(work / "dorn.toml", "\n".join(lines) + "\n")


def _count_locked(work):
    lock = work / "dorn.lock"
    if not lock.is_file():
        return 0
    return lock.read_text().count("[[package]]")


def git_registry_suite(session_cls, failed, dorn_cmd, scratch, registry_repo, repeat):
    registry_repo = Path(registry_repo).resolve()
    if not (registry_repo / ".git").exists():
        raise failed(f"dorn-project/registry checkout not found at {registry_repo}")

    commits = _snapshot_commits(registry_repo)
    if not commits:
        raise failed(f"no git-index/v1/manifest.json commits found in {registry_repo}")
    new_commit = commits[0]
    old_commit = commits[1] if len(commits) > 1 else None
    new_pkgs = _index_package_count(registry_repo, new_commit)
    old_pkgs = _index_package_count(registry_repo, old_commit) if old_commit else max(1, new_pkgs - 183)

    workloads = [
        (f"cold-clone-1pkg ({new_pkgs}-pkg index)", "cold", SINGLE_ROOT),
        (f"cold-clone-20pkg ({new_pkgs}-pkg index)", "cold", TWENTY_ROOTS),
        (f"incremental-sync-20pkg ({old_pkgs}->{new_pkgs} pkgs)", "incremental", TWENTY_ROOTS),
        (f"offline-lock-20pkg ({new_pkgs}-pkg index)", "offline", TWENTY_ROOTS),
    ]
    entries = []
    for label, mode, roots in workloads:
        item = {"workload": label, "tool": "dorn"}
        entries.append(item)
        if dorn_cmd is None:
            item["status"] = "skipped: executable unavailable"
            continue
        samples = []
        try:
            for i in range(repeat):
                print(f"git-registry: {label} {i + 1}/{repeat}", flush=True)
                slug = f"{mode}-{len(roots)}-{i + 1}"
                session = session_cls("dorn", dorn_cmd, scratch / slug)
                session.env["DORN_OFFLINE"] = "0"
                work = session.work
                cache = work / "dorn-cache"
                mirror = work / "registry.git"
                if mode == "cold":
                    _make_bare_mirror(registry_repo, mirror, new_commit)
                    _write_manifest(work, mirror, roots)
                    _, sample = session.call(["--cache-dir", cache, "lock"], measured=True)
                elif mode == "incremental":
                    if old_commit is not None:
                        _make_bare_mirror(registry_repo, mirror, old_commit)
                    else:
                        _make_bare_mirror(registry_repo, mirror, new_commit)
                        prior_oid, _ = _make_subset_commit(mirror, new_commit, old_pkgs, roots)
                        _git(mirror, "update-ref", "refs/heads/main", prior_oid)
                    _write_manifest(work, mirror, roots)
                    # Warm cache at the previous snapshot, outside timed section.
                    session.call(["--cache-dir", cache, "lock"])
                    # Advance mirror to the latest snapshot and re-lock.
                    _git(mirror, "update-ref", "refs/heads/main", new_commit)
                    (work / "dorn.lock").unlink(missing_ok=True)
                    _, sample = session.call(["--cache-dir", cache, "lock"], measured=True)
                else:
                    _make_bare_mirror(registry_repo, mirror, new_commit)
                    _write_manifest(work, mirror, roots)
                    # Warm cache at the latest snapshot, then measure pure offline lock.
                    session.call(["--cache-dir", cache, "lock"])
                    (work / "dorn.lock").unlink(missing_ok=True)
                    _, sample = session.call(["--cache-dir", cache, "--offline", "lock"], measured=True)
                samples.append({
                    "seconds": sample["seconds"],
                    "peak_rss_bytes": sample["peak_rss_bytes"],
                    "packages": _count_locked(work),
                    "storage_bytes": bytes_in(cache),
                })
            item["samples"] = samples
        except (failed, OSError, subprocess.CalledProcessError) as exc:
            item["status"] = f"failed: {exc}"
            print(item["status"], flush=True)
    return entries
