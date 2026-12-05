"""Run under pinned Spack's Python to register metadata-only cache markers."""

import json
from pathlib import Path
import sys

from spack.spec import Spec
from spack.store import STORE


def populate(template, entries):
    hashes = []
    with STORE.db.write_transaction():
        for name, version, flag in entries:
            spec = Spec(f"benchcompare.{name}@={version}{flag} build_system=generic")
            spec.architecture = template.architecture.copy()
            spec.compiler = template.compiler.copy()
            for edge in template.edges_to_dependencies():
                spec.add_dependency_edge(edge.spec, depflag=edge.depflag, virtuals=edge.virtuals)
            spec._finalize_concretization()
            STORE.layout.create_install_directory(spec)
            STORE.db._add(spec, explicit=True, allow_missing=True)
            hashes.append(spec.dag_hash())
    return hashes


if __name__ == "__main__":
    template = Spec.from_json(Path(sys.argv[1]).read_text())
    entries = json.loads(Path(sys.argv[2]).read_text())
    print(json.dumps(populate(template, entries)))
