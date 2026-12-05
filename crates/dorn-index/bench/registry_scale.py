#!/usr/bin/env python3
"""Generate synthetic Git registry v1 metadata and measure local builds and Git transfer."""

import argparse
import gzip
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile


REGISTRY = "https://scale.example.test/registry"
ISSUED = "1735689600"
EXPIRES = "1735776000"


def run(*args, cwd, **kwargs):
    return subprocess.run(args, cwd=cwd, check=True, **kwargs)


def git(root, *args, **kwargs):
    return run("git", *args, cwd=root, **kwargs)


def encode(path, doc):
    path.write_text(json.dumps(doc, sort_keys=True, separators=(",", ":")) + "\n")


def name(i):
    return f"team-{i % 100:03d}/package-{i:06d}"


def source(root, i):
    return root / "packages" / name(i) / "index.json"


def populate(root, count):
    for i in range(count):
        path = source(root, i)
        path.parent.mkdir(parents=True)
        doc = {"schema": 1, "name": name(i), "versions": []}
        for patch in range(3):
            version = f"1.0.{patch}"
            key = f"{name(i)}@{version}".encode()
            deps = [
                {
                    "name": dep, "source": None, "req": "^1.0", "cfg": None,
                    "features": [], "optional": False, "default_features": True,
                }
                for dep in sorted(name(i - n) for n in (1, 2, 3) if i >= n)
            ]
            doc["versions"].append({
                "version": version,
                "yanked": False,
                "metadata": {"license": "MIT", "language": "c", "homepage": None},
                "source": {
                    "url": f"https://scale.example.test/{name(i)}/{version}.tar.gz",
                    # Unfetched synthetic pins with realistic entropy; not published.
                    "blake3": "blake3:" + hashlib.sha256(b"cas" + key).hexdigest(),
                    "sha256": hashlib.sha256(b"upstream" + key).hexdigest(),
                    "sha512": None,
                    "strip_components": 1,
                },
                "dependencies": deps,
                "features": {"default": []},
                "build": {"backend": "cmake", "options": {"shared": "OFF"}, "recipe": None, "patches": []},
                "provenance": {
                    "ecosystem": "dorn", "status": "native", "upstream_url": None,
                    "upstream_ref": None, "upstream_revision": None, "importer_version": None,
                },
            })
        encode(path, doc)


def measure(binary, root, title, *args):
    result = run(
        "/usr/bin/time", "-f", "%e %M", binary, *args, cwd=root,
        text=True, stderr=subprocess.PIPE,
    )
    seconds, rss = result.stderr.split()
    print(f"{title}: {seconds} s, {rss} KiB peak RSS", flush=True)


def commit(root, message):
    git(root, "add", "git-index/v1", "packages")
    git(root, "-c", "user.name=Dorn bench", "-c", "user.email=bench@example.test",
        "commit", "-qm", message)
    return git(root, "rev-parse", "HEAD", stdout=subprocess.PIPE, text=True).stdout.strip()


def update_pack(root, old, new):
    payload = git(
        root, "pack-objects", "--revs", "--stdout", "--delta-base-offset", "--thin",
        input=f"{new}\n^{old}\n".encode(), stdout=subprocess.PIPE,
    ).stdout
    manifest_oid = git(root, "rev-parse", f"{new}:git-index/v1/manifest.json",
                       stdout=subprocess.PIPE, text=True).stdout.strip()
    # Resolve thin bases in an isolated object directory so measuring a pack
    # does not change the packs used by the next simulated fetch.
    with tempfile.TemporaryDirectory(dir=root.parent) as objects:
        packs = Path(objects) / "pack"
        packs.mkdir()
        env = dict(os.environ, GIT_OBJECT_DIRECTORY=objects,
                   GIT_ALTERNATE_OBJECT_DIRECTORIES=str(root / ".git/objects"))
        pack_id = git(root, "index-pack", "--stdin", "--fix-thin", "--keep",
                      env=env, input=payload, stdout=subprocess.PIPE).stdout.decode().split()[-1]
        listing = git(root, "verify-pack", "-v", str(packs / f"pack-{pack_id}.idx"),
                      stdout=subprocess.PIPE, text=True).stdout
    manifest_line = next(line.split() for line in listing.splitlines() if line.startswith(manifest_oid))
    return len(payload), int(manifest_line[3])


def benchmark(binary, work, count):
    with tempfile.TemporaryDirectory(prefix=f"dorn-scale-{count}-", dir=work) as work:
        work = Path(work)
        root = work / "registry"
        root.mkdir()
        git(root, "init", "-q", "--object-format=sha256")
        populate(root, count)
        seed = work / "test.seed"
        pin = work / "test.pin"
        run(binary, "keygen", "--key", seed, "--public-key", pin, cwd=root)

        def publish(sequence, label):
            measure(binary, root, f"{label} build", "build", "--registry", REGISTRY,
                    "--sequence", str(sequence), "--issued-at", ISSUED, "--expires-at", EXPIRES)
            run(binary, "sign", "--key", seed, cwd=root)
            return commit(root, label)

        print(f"{count} packages, 3 versions/package, up to 3 dependencies/release", flush=True)
        old = publish(1, "initial")
        measure(binary, root, "initial verify", "verify", "--registry", REGISTRY,
                "--trusted-key", pin, "--now", ISSUED)
        manifest = (root / "git-index/v1/manifest.json").read_bytes()
        zstd = run("zstd", "-q", "-3", "-c", cwd=root, input=manifest, stdout=subprocess.PIPE).stdout
        manifest_oid = git(root, "rev-parse", "HEAD:git-index/v1/manifest.json", stdout=subprocess.PIPE).stdout
        manifest_pack = git(root, "pack-objects", "--stdout", input=manifest_oid, stdout=subprocess.PIPE).stdout
        print(f"manifest: {len(manifest)} B raw, {len(gzip.compress(manifest, mtime=0))} B gzip-9,"
              f" {len(zstd)} B zstd-3, {len(manifest_pack)} B standalone Git pack", flush=True)
        # Yank a single version per selected package, including changes across namespaces.
        for sequence, changed in enumerate((1, 100), start=2):
            start = 0 if changed == 1 else 1
            for i in range(start, start + changed):
                path = source(root, i)
                doc = json.loads(path.read_bytes())
                doc["versions"][0]["yanked"] = True
                encode(path, doc)
            new = publish(sequence, f"{changed} changed package(s)")
            total, manifest_entry = update_pack(root, old, new)
            print(f"{changed} changed package(s) thin Git pack: {total} B ({manifest_entry} B manifest)",
                  flush=True)
            old = new


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bin", type=Path, required=True)
    parser.add_argument("--work-dir", type=Path, default=Path(os.getcwd()))
    args = parser.parse_args()
    for count in (10_000, 50_000):
        benchmark(args.bin.resolve(strict=True), args.work_dir.resolve(strict=True), count)


if __name__ == "__main__":
    main()
