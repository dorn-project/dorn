"""Fill package-manager checksums from the assembled release bundle."""

import re
import sys
from pathlib import Path


def main(bundle: Path) -> None:
    checksums = {
        asset: digest
        for digest, asset in map(str.split, (bundle / "SHA256SUMS.txt").read_text().splitlines())
    }
    root = Path(__file__).parent
    for source in (root / "homebrew/dorn.rb", root / "scoop/dorn.json", *sorted(root.glob("winget/*.yaml"))):

        def substitute(match: re.Match[str]) -> str:
            asset = match[1]
            digest = checksums.get(asset, "")
            if not re.fullmatch(r"[0-9a-f]{64}", digest):
                raise SystemExit(f"{source.name}: missing or invalid checksum for {asset}")
            return match[0].removesuffix("REPLACE_WITH_SHA256") + digest

        rendered = re.sub(
            r'/([^/"\s]+\.(?:tar\.gz|zip))"?,?\n[^\n]*?REPLACE_WITH_SHA256\b',
            substitute,
            source.read_text(),
        )
        if "REPLACE_WITH_SHA256" in rendered:
            raise SystemExit(f"{source.name}: unresolved checksum placeholder")
        (bundle / source.name).write_text(rendered)

if __name__ == "__main__":
    main(Path(sys.argv[1]))
