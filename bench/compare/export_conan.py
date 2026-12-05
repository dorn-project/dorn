"""Export synthetic recipes through the pinned Conan release's public API."""

from pathlib import Path
import sys

from conan.api.conan_api import ConanAPI


if __name__ == "__main__":
    api = ConanAPI()
    for path in sorted(Path(sys.argv[1]).glob("*/*/conanfile.py")):
        api.export.export(str(path), path.parent.parent.name, path.parent.name, None, None)
