"""Git-registry cold-clone, incremental-sync, and offline-lock benchmarks against dorn-project/registry."""

import shutil
import subprocess
from pathlib import Path

from bench.compare.build import bytes_in
from bench.solver import universe

OLD_COMMIT = "85a6d22"  # sequence 1: 651 packages
NEW_COMMIT = "99757f1"  # sequence 2: 834 packages (+183 packages)


def _trusted_key(registry_repo):
    # Only include trusted-keys while the registry still carries a staging key file.
    key_file = Path(registry_repo) / "keys" / "staging.pub"
    return key_file.read_text().strip() if key_file.is_file() else None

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


def _write_manifest(work, mirror, deps, trusted_key=None):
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
    ]
    if trusted_key:
        lines.append(f'trusted-keys = ["{trusted_key}"]')
    lines.extend(['', '[dependencies]'])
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

    trusted_key = _trusted_key(registry_repo)
    workloads = [
        ("cold-clone-1pkg (834-pkg index)", "cold", SINGLE_ROOT),
        ("cold-clone-20pkg (834-pkg index)", "cold", TWENTY_ROOTS),
        ("incremental-sync-20pkg (651->834 pkgs)", "incremental", TWENTY_ROOTS),
        ("offline-lock-20pkg (834-pkg index)", "offline", TWENTY_ROOTS),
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
                    _make_bare_mirror(registry_repo, mirror, NEW_COMMIT)
                    _write_manifest(work, mirror, roots, trusted_key)
                    _, sample = session.call(["--cache-dir", cache, "lock"], measured=True)
                elif mode == "incremental":
                    _make_bare_mirror(registry_repo, mirror, OLD_COMMIT)
                    _write_manifest(work, mirror, roots, trusted_key)
                    # Warm cache at sequence 1 (651 packages), outside timed section.
                    session.call(["--cache-dir", cache, "lock"])
                    # Advance mirror to sequence 2 (834 packages) and re-lock.
                    full_new = subprocess.check_output(
                        ["git", "-C", str(registry_repo), "rev-parse", NEW_COMMIT], text=True
                    ).strip()
                    _git(mirror, "update-ref", "refs/heads/main", full_new)
                    (work / "dorn.lock").unlink(missing_ok=True)
                    _, sample = session.call(["--cache-dir", cache, "lock"], measured=True)
                else:
                    _make_bare_mirror(registry_repo, mirror, NEW_COMMIT)
                    _write_manifest(work, mirror, roots, trusted_key)
                    # Warm cache at sequence 2, then measure pure offline lock.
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
