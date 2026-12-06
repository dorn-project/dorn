import re
import subprocess
from pathlib import Path
from urllib.parse import unquote, urlsplit


def markdown(path):
    text = path.read_text(encoding="utf-8")
    return re.sub(r"^ *(`{3,}|~{3,})[^\n]*\n.*?^ *\1[^\n]*$", "", text, flags=re.M | re.S)


def anchors(text):
    result = set(re.findall(r'<a\s+(?:id|name)="([^"]+)"', text))
    counts = {}
    for heading in re.findall(r"^#{1,6} +(.*?) *#* *$", text, re.M):
        slug = re.sub(r"[^\w\- ]", "", heading.lower()).replace(" ", "-")
        count = counts.get(slug, 0)
        counts[slug] = count + 1
        result.add(f"{slug}-{count}" if count else slug)
    return result


def main():
    files = subprocess.check_output(["git", "ls-files", "-z", "--", "*.md"])
    errors = []
    for filename in subprocess.check_output(["git", "ls-files", "-z", "*.rs"]).decode().split("\0")[:-1]:
        source = Path(filename)
        includes = re.findall(r'include_(?:bytes|str)!\s*\(\s*"([^"]+\.md)"', source.read_text(encoding="utf-8"))
        for include in includes:
            target = (source.parent / include).resolve().relative_to(Path.cwd())
            if target != Path("ARCHITECTURE.md") and target.parts[0] != "crates":
                errors.append(f"{source}: classify the Rust Markdown input {target} as code in ci.yml")
    checked = 0
    for filename in files.decode().split("\0")[:-1]:
        path = Path(filename)
        for link in re.findall(r"\]\(([^)\s]+)\)", markdown(path)):
            url = urlsplit(link)
            if url.scheme or url.netloc:
                continue
            link_path = unquote(url.path)
            if link_path.startswith("/"):
                target = Path(link_path.lstrip("/"))
            else:
                target = path.parent / link_path if link_path else path
            if not target.exists():
                errors.append(f"{path}: missing target {link}")
            elif url.fragment and target.suffix == ".md" and unquote(url.fragment) not in anchors(markdown(target)):
                errors.append(f"{path}: missing anchor {link}")
            checked += 1
    if Path("bench/charts/generate.py").exists():
        expected = {
            "README.md": ("Overview", "Performance", "Features", "Installation", "Quick Start",
                          "Platform Support", "Documentation", "Contributing", "License"),
            "docs/benchmarks.md": ("Overview", "Dependency Resolution", "Memory Consumption",
                                   "Cold Build", "Binary Cache Reuse", "Installation", "Storage Efficiency",
                                   "Solution Quality", "Registry Performance", "Methodology and Limitations",
                                   "Reproduction Instructions"),
            "docs/solver.md": ("Optimization Problem", "Competitor Algorithms", "Solution Quality",
                               "Optimality Proof Rate", "Time to Optimal Solution", "Memory Consumption",
                               "Scalability", "Methodology", "Reproduction Instructions"),
        }
        for filename, headings in expected.items():
            if tuple(re.findall(r"^## +(.+)$", markdown(Path(filename)), re.M)) != headings:
                errors.append(f"{filename}: unexpected heading order")
    if errors:
        raise SystemExit("\n".join(errors))
    print(f"Checked {checked} local Markdown links and anchors.")


if __name__ == "__main__":
    main()
