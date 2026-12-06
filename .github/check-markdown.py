import re
import subprocess
from html import unescape
from pathlib import Path
from urllib.parse import unquote, urlsplit


FENCE = re.compile(r"^ {0,3}(`{3,}|~{3,})(.*)$")
CODE = re.compile(r"(?<!`)(`+)(?!`)(.*?)(?<!`)\1(?!`)", re.S)
LABEL = r"\[(?:\\.|[^\[\]\\])*\]"
TITLE = r"""(?:"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|\((?:\\.|[^)\\])*\))"""
FRONTMATTER_KEY = re.compile(r"^[A-Za-z_][\w-]*:(?:[ \t]+.*)?$")
FRONTMATTER_CONTINUATION = re.compile(r"^[ \t]+[^ \t#]")


def markdown(path):
    source = path.read_text(encoding="utf-8").splitlines()
    if source and source[0] == "---" and "---" in source[1:]:
        end = source.index("---", 1)
        if end > 1 and FRONTMATTER_KEY.fullmatch(source[1]) and all(
            FRONTMATTER_KEY.fullmatch(line) or FRONTMATTER_CONTINUATION.match(line)
            for line in source[2:end]
        ):
            source = source[end + 1:]
    lines = []
    fence = ""
    for line in source:
        marker = FENCE.match(line)
        if fence:
            if marker and marker[1].startswith(fence) and not marker[2].strip():
                fence = ""
            lines.append("")
        elif marker and (marker[1][0] != "`" or "`" not in marker[2]):
            fence = marker[1]
            lines.append("")
        else:
            lines.append(line)
    return "\n".join(lines)


def unescape_punctuation(text):
    return re.sub(r"\\([!-/:-@[-`{-~])", r"\1", text)


def destination(text, start):
    pos = start
    while pos < len(text) and text[pos].isspace():
        pos += 1
    start = pos
    if text.startswith("<", pos):
        match = re.match(r"<((?:\\.|[^<>\n\\])*)>", text[pos:])
        if match:
            return unescape_punctuation(match[1]), pos + match.end()
        return None
    depth = 0
    while pos < len(text) and not text[pos].isspace():
        if text[pos] == "\\" and pos + 1 < len(text) and not text[pos + 1].isspace():
            pos += 2
            continue
        if text[pos] == "(":
            depth += 1
        elif text[pos] == ")":
            if not depth:
                break
            depth -= 1
        pos += 1
    if not depth:
        return unescape_punctuation(text[start:pos]), pos
    return None


def link_targets(text):
    labels = []
    for marker in re.finditer(r"\\[^\n]|[\[\]]", text):
        if marker[0] == "[":
            labels.append(marker.start())
        elif marker[0] == "]" and labels:
            start, end = labels.pop(), marker.end()
            inline = text.startswith("(", end)
            definition = text.startswith(":", end) and re.fullmatch(
                r" {0,3}", text[text.rfind("\n", 0, start) + 1:start]
            )
            if not (inline or definition):
                continue
            parsed = destination(text, end + 1)
            if parsed is None:
                continue
            url, pos = parsed
            tail = rf"(?:\s+{TITLE})?\s*\)" if inline else rf"(?:[ \t]+{TITLE})?[ \t]*(?=\n|$)"
            close = re.match(tail, text[pos:])
            if close:
                yield start, end - 1, pos + close.end(), inline, url


def links(text):
    text = CODE.sub(lambda match: re.sub(r"[^\n]", " ", match[0]), text)
    for _, _, _, _, url in link_targets(text):
        if url:
            yield url


def visible_text(text):
    spans = []

    def retain_code(match):
        spans.append(match[2])
        return f"\0{len(spans) - 1}\0"

    text = CODE.sub(retain_code, text)
    markup = []
    for start, label_end, end, inline, _ in link_targets(text):
        if inline:
            markup.extend(((start, start + 1), (label_end, end)))
    for start, end in sorted(markup, reverse=True):
        text = text[:start] + text[end:]
    text = re.sub(rf"({LABEL}){LABEL}", r"\1", text)
    text = re.sub(r"</?[A-Za-z][^>]*>", "", text)
    text = re.sub(r"(?<!\w)(_+)(\S.*?\S|\S)\1(?!\w)", r"\2", text)
    text = re.sub(r"[*~]", "", text)
    text = re.sub(r"\0(\d+)\0", lambda match: spans[int(match[1])], text)
    return unescape(unescape_punctuation(text))


def headings(text):
    previous = ""
    for line in text.splitlines():
        atx = re.match(r"^ {0,3}(#{1,6})[ \t]+(.*)$", line)
        setext = re.fullmatch(r" {0,3}(=+|-+)[ \t]*", line)
        if atx:
            yield len(atx[1]), re.sub(r"[ \t]+#+[ \t]*$", "", atx[2]).strip()
        elif setext and previous:
            yield (1 if setext[1][0] == "=" else 2), previous
        previous = line.strip() if line.strip() and not (atx or setext or line.startswith("    ")) else ""


def anchors(text):
    result = set(re.findall(r"""<a\s+(?:id|name)=["']([^"']+)["']""", text))
    used = set()
    for _, heading in headings(text):
        visible = visible_text(heading).lower().strip()
        base = re.sub(r"[^\w\- ]", "", visible).replace(" ", "-")
        slug, count = base, 0
        while slug in used:
            count += 1
            slug = f"{base}-{count}"
        used.add(slug)
    return result | used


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
        for link in links(markdown(path)):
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
            "README.md": ("Overview", "Performance", "Features", "Installation", "Quick start",
                          "Platform support", "Documentation", "Contributing", "License"),
            "docs/performance/benchmarks.md": (
                "Dependency resolution", "Memory consumption", "Cold build",
                "Binary cache reuse", "Installation", "Storage efficiency", "Solution quality",
                "Registry performance", "Methodology and limitations", "Reproduction instructions",
            ),
            "docs/performance/solver.md": (
                "Optimization problem", "Competitor algorithms", "Solution quality",
                "Optimality proof rate", "Time to optimal solution", "Memory consumption",
                "Scalability", "Methodology", "Reproduction instructions",
            ),
        }
        for filename, titles in expected.items():
            if tuple(title for level, title in headings(markdown(Path(filename))) if level == 2) != titles:
                errors.append(f"{filename}: unexpected heading order")
    if errors:
        raise SystemExit("\n".join(errors))
    print(f"Checked {checked} local Markdown links and anchors.")


if __name__ == "__main__":
    main()
