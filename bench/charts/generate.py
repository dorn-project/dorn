"""Generate or check the public SVG figures against the committed samples."""

import argparse
import json
import math
from pathlib import Path
from statistics import median
from xml.sax.saxutils import escape


HERE = Path(__file__).resolve().parent
RESULTS = HERE.parent / "results"
COMPARE = "compare/2026-12-05-linux-x86_64.json"
SOLVER = "solver/2026-12-05-linux-x86_64-solver-final.json"
TOOLS = {"dorn": "Dorn", "conan": "Conan", "vcpkg": "vcpkg", "spack": "Spack"}
SOLVERS = {
    "auto": "Dorn", "pubgrub": "PubGrub", "resolvo": "Resolvo", "clingo": "Clingo", "rc2": "RC2",
}
FEASIBILITY_SOLVERS = {"pubgrub", "resolvo"}
NO_OPTIMALITY_PROOF = "No optimality proof (feasibility solver)"
SIZES = (8, 24, 64)
SOLVER_SIZES = (250, 1000, 4000)
MIB = 1024**2
WIDTH = 640
LEFT, RIGHT = 140, 532
COLORS = ("#078b83", "#657a91", "#81838f", "#626873", "#8c8c8c")
STYLES = """
  svg { font-family: system-ui, sans-serif; }
  text { fill: #222a34; font-size: 17px; }
  .title { font-size: 23px; font-weight: 700; }
  .note, .tick { fill: #505e70; font-size: 15px; }
  .head { font-weight: 650; }
  .axis { stroke: #84909e; stroke-opacity: .45; }
  @media (prefers-color-scheme: dark) {
    text { fill: #e8edf2; }
    .note, .tick { fill: #b4bfcb; }
    .axis { stroke: #a7b3bf; }
  }
"""


def label(x, y, value, cls="", anchor="start"):
    return f'<text x="{x}" y="{y}" class="{cls}" text-anchor="{anchor}">{escape(str(value))}</text>'


def guide(x1, y1, x2, y2):
    return f'<line class="axis" x1="{x1}" y1="{y1}" x2="{x2}" y2="{y2}"/>'


def rect(x, y, width, color, opacity=1):
    return f'<rect x="{x}" y="{y}" width="{width:.2f}" height="14" fill="{color}" opacity="{opacity}"/>'


def svg(title, subtitle, height, elements):
    header = [
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {WIDTH} {height}" role="img" aria-labelledby="title desc">',
        f'<title id="title">{escape(title)}</title>',
        f'<desc id="desc">{escape(subtitle)}</desc>',
        f"<style>{STYLES}</style>",
        label(16, 30, title, "title"),
        label(16, 54, subtitle, "note"),
    ]
    return "\n".join([*header, *elements, "</svg>", ""])


def fmt(value, decimals=3):
    return f"{value:,.{decimals}f}".rstrip("0").rstrip(".") if not isinstance(value, int) else f"{value:,}"


def axis_position(value, ticks, log):
    if log:
        value, low, high = map(math.log10, (value, ticks[0], ticks[-1]))
    else:
        low, high = ticks[0], ticks[-1]
    return (value - low) / (high - low)


def bars(title, subtitle, unit, ticks, panels, *, log=False, note=None, decimals=3):
    """A row is (label, number or status, color, optional stacked second value)."""
    elements = []
    y = 73
    for group, rows in panels:
        right = 475 if any(len(row) > 3 for row in rows) else RIGHT
        if group:
            elements.append(label(16, y + 14, group, "head"))
            y += 25
        bottom = y + len(rows) * 27
        for tick in ticks:
            at = round(LEFT + (right - LEFT) * axis_position(tick, ticks, log))
            elements.extend([guide(at, y, at, bottom), label(at, bottom + 16, fmt(tick), "tick", "middle")])
        for name, value, color, *extra in rows:
            elements.append(label(16, y + 17, name))
            if isinstance(value, str):
                elements.append(label(LEFT + 6, y + 17, value, "note"))
            else:
                parts = (value, *extra)
                assert sum(parts) <= ticks[-1] and all(v >= ticks[0] for v in parts)
                widths = [(right - LEFT) * axis_position(v, ticks, log) for v in parts]
                for i, width in enumerate(widths):
                    elements.append(rect(round(LEFT + sum(widths[:i]), 2), y + 5, width, color, 1 if i == 0 else .48))
                display = " + ".join(fmt(part, decimals) for part in parts)
                elements.append(label(WIDTH - 12, y + 17, display, "", "end"))
            y += 27
        y += 34
    elements.append(label((LEFT + RIGHT) // 2, y, unit + (" · logarithmic scale" if log else ""), "note", "middle"))
    if note:
        y += 24
        elements.append(label(16, y, note, "note"))
    return svg(title, subtitle, y + 13, elements)


def lines(title, subtitle, unit, ticks, sizes, series, *, log=False):
    # Print values below the plot so coincident lines never obscure measurements.
    xs = [LEFT + 45 + round(300 * axis_position(size, sizes, True)) for size in sizes]
    elements = []
    for tick in ticks:
        y = round(250 - 161 * axis_position(tick, ticks, log))
        elements.extend([guide(xs[0], y, xs[-1], y), label(xs[0] - 10, y + 5, fmt(tick), "tick", "end")])
    for x, size in zip(xs, sizes):
        elements.extend([guide(x, 89, x, 250), label(x, 273, f"{size:,}", "tick", "middle")])
    elements.append(label((xs[0] + xs[-1]) // 2, 295, "Packages · logarithmic scale", "note", "middle"))
    elements.append(label(16, 78, unit + (" · logarithmic scale" if log else ""), "note"))
    for i, (name, values) in enumerate(series.items()):
        color = COLORS[i]
        points = [
            (x, round(250 - 161 * axis_position(v, ticks, log))) for x, v in zip(xs, values)
        ]
        coordinates = " ".join(f"{x},{y}" for x, y in points)
        dash = ("", "6 3", "2 3", "9 3 2 3", "10 4")[i]
        elements.append(f'<polyline points="{coordinates}" fill="none" stroke="{color}" stroke-width="2.5" stroke-dasharray="{dash}"/>')
        for x, y in points:
            elements.append(f'<circle cx="{x}" cy="{y}" r="3" fill="{color}"/>')
        y = 324 + i * 25
        elements.extend([rect(16, y - 12, 11, color), label(34, y, name)])
        elements.extend(label(x, y, fmt(v), "", "middle") for x, v in zip(xs, values))
    return svg(title, subtitle, 319 + len(series) * 25, elements)


def table_value(entry, key, divisor=1):
    values = [r[key] for r in entry.get("samples", []) if r.get(key) is not None and "rejected" not in r]
    if values:
        return median(values) / divisor
    status = entry.get("status", "")
    if status.startswith("skipped:"):
        return "Unsupported"
    if status.startswith("rejected"):
        return "Version conflict"
    return "Not measured"


def tool_rows(tools, values):
    return [(name, value, color) for name, value, color in zip(tools.values(), values, COLORS)]


def manager_figures(data):
    resolution = {(r["workload"], r["tool"]): r for r in data["resolve"]["entries"]}
    build = {r["tool"]: r for r in data["build"]["entries"]}
    lower = [f"{size} / lower-only" for size in ("small", "medium", "large")]
    bounded = [w.replace("lower-only", "bounded") for w in lower]
    subtitle = "Linux x86-64 · production CLIs"
    times = (0.001, 0.01, 0.1, 1, 10, 100)
    figures = {
        "overview": bars("Package manager performance", subtitle + " · median wall time", "Seconds", times, [
            ("Resolve · 64 packages, lower-only", tool_rows(TOOLS, [
                table_value(resolution[(lower[-1], tool)], "seconds") for tool in TOOLS
            ])),
            ("Cold build · zlib, fmt, LZ4", tool_rows(TOOLS, [table_value(build[t], "cold_seconds") for t in TOOLS])),
            ("Binary cache reuse · same libraries", tool_rows(TOOLS, [table_value(build[t], "reuse_seconds") for t in TOOLS])),
        ], log=True),
        "resolution": lines("Dependency resolution", "Lower-only graphs · Linux x86-64 · five trials per cell", "Median seconds", times, SIZES, {
            name: [table_value(resolution[(w, tool)], "seconds") for w in lower] for tool, name in TOOLS.items()
        }, log=True),
        "resolution-memory": bars("Peak memory during resolution", "64 packages · Linux x86-64 · five trials per cell", "Median MiB",
                                  (1, 10, 100, 1000), [
            (name, tool_rows(TOOLS, [table_value(resolution[(w, t)], "peak_rss_bytes", MIB) for t in TOOLS]))
            for name, w in [("Lower-only", lower[-1]), ("Bounded · successful resolutions only", bounded[-1])]
        ], log=True),
    }
    for slug, title, field in [
        ("cold-build", "Cold build", "cold_seconds"),
        ("binary-reuse", "Binary cache reuse", "reuse_seconds"),
        ("installation", "Installation / deployment", "install_seconds"),
    ]:
        figures[slug] = bars(title, "zlib, fmt, LZ4 · Linux x86-64 · three trials", "Median seconds", times,
                             [("", tool_rows(TOOLS, [table_value(build[t], field) for t in TOOLS]))], log=True)
    figures["storage"] = bars("Cache and installation storage", "zlib, fmt, LZ4 · Linux x86-64 · three trials", "Median MiB · cache + prefix",
                              (0, 20, 40, 60, 80), [("", [
        (name, table_value(build[t], "storage_bytes", MIB), color, table_value(build[t], "prefix_bytes", MIB))
        for (t, name), color in zip(TOOLS.items(), COLORS)
    ])])
    fixtures = data["resolve"]["entries"] + data["ecosystem"]["entries"]
    for kind in ("lower-only", "bounded"):
        assert sum(kind in r["workload"] and r["tool"] == "dorn" for r in fixtures) == 4
    panels = []
    for kind, label_ in [("lower-only", "Lower-only · four fixtures"), ("bounded", "Bounded · four fixtures")]:
        values = []
        for tool in TOOLS:
            runs = [r for r in fixtures if kind in r["workload"] and r["tool"] == tool]
            solved = sum(any("version_distance" in s for s in r.get("samples", [])) for r in runs)
            if not any(r.get("samples") for r in runs):
                values.append("Unsupported")
            elif not solved and all(r.get("status", "").endswith("version conflict") for r in runs):
                values.append("0 (version conflicts)")
            else:
                values.append(100 * solved / len(runs))
        panels.append((label_, tool_rows(TOOLS, values)))
    figures["resolution-success"] = bars("Dependency resolution success", "Seeded and extracted graphs",
                                         "% of fixtures with a valid solution", (0, 25, 50, 75, 100), panels, decimals=1)
    registry = data["git-registry"]["entries"]
    for slug, title, rows in [
        ("registry-cold", "Cold Git synchronization", registry[:2]),
        ("registry-incremental", "Incremental Git synchronization", registry[2:3]),
        ("registry-offline", "Offline Git resolution", registry[3:]),
    ]:
        figures[slug] = bars(title, "Local Git transport · Linux x86-64 · five trials", "Median milliseconds",
                             (0, 150, 300, 450, 600, 750), [
            (r["workload"], [("Dorn", table_value(r, "seconds", .001), COLORS[0])]) for r in rows
        ])
    return figures


def solver_figures(data):
    graphs = data["graphs"]
    cells = [(g, next(b["solvers"] for b in g["budgets"] if b["seconds"] == 5)) for g in graphs]
    trials = {s: [(g, r) for g, cell in cells for r in cell[s]] for s in SOLVERS}
    scope = f"{len(graphs)} graphs · {data['repeat']} trials per graph · 5 s budget"
    timeouts = [f"{SOLVERS[s]}: {n}" for s, rows in trials.items()
                if (n := sum(r["status"] == "timeout" for _, r in rows))]
    timeout_note = "Timeouts · " + "; ".join(timeouts) if timeouts else "No timeouts"
    rates = {}
    for slug, title, predicate in [
        ("optimal-rate", "Optimal solution rate", lambda g, r: r.get("objective") == g["reference"]["objective"]),
        ("proof-rate", "Proven optimality rate", lambda g, r: r["proven_optimal"]),
    ]:
        values = [
            NO_OPTIMALITY_PROOF if slug == "proof-rate" and solver in FEASIBILITY_SOLVERS
            else 100 * sum(predicate(g, r) for g, r in rows) / len(rows)
            for solver, rows in trials.items()
        ]
        rates[slug] = bars(title, scope + " · timeouts count in denominator", "% of trials", (0, 25, 50, 75, 100),
                           [("", tool_rows(SOLVERS, values))], note=timeout_note, decimals=1)
    gaps = []
    for graph, cell in cells:
        if graph["packages"] != 4000:
            continue
        values = []
        for solver in SOLVERS:
            samples = [r["miss_gap"] for r in cell[solver] if r["miss_gap"] is not None]
            values.append(median(samples) if samples else "Timeout · no measured gap")
        gaps.append((graph["name"], tool_rows(SOLVERS, values)))
    rates["optimality-gap"] = bars("Optimality gap at 4,000 packages", "Median compile-miss gap · 5 s budget · feasible results only",
                                  "Compile-miss cost above proven optimum", (0, 40000, 80000, 120000, 160000), gaps)
    proof_time = []
    for solver, rows in trials.items():
        times = [r["wall_seconds"] for _, r in rows if r["proven_optimal"]]
        proof_time.append(NO_OPTIMALITY_PROOF if solver in FEASIBILITY_SOLVERS else median(times) if times else "No proof")
    rates["time-to-proof"] = bars("Time to proven optimality", scope + " · proof trials only", "Median wall seconds",
                                  (.01, .1, 1, 10), [("", tool_rows(SOLVERS, proof_time))], log=True, note=timeout_note)
    rates["solver-memory"] = bars("Solver peak memory", scope + " · includes timeouts", "Median MiB", (1, 10, 100, 1000, 10000),
                                  [("", tool_rows(SOLVERS, [
        median(r["peak_rss_bytes"] for _, r in rows if r.get("peak_rss_bytes") is not None) / MIB
        for rows in trials.values()
    ]))], log=True, note=timeout_note)
    rates["scalability"] = lines("Solver scalability", "Dorn · five synthetic graph families · 5 s budget",
                                 "Median wall seconds", (.01, .1, 1, 10), SOLVER_SIZES, {"Dorn": [
        median(r["wall_seconds"] for g, r in trials["auto"] if g["packages"] == size and "provenance" not in g)
        for size in SOLVER_SIZES
    ]}, log=True)
    return rates


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="fail if checked-in charts differ")
    args = parser.parse_args()
    figures = manager_figures(json.loads((RESULTS / COMPARE).read_text(encoding="utf-8")))
    figures.update(solver_figures(json.loads((RESULTS / SOLVER).read_text(encoding="utf-8"))))
    stale = []
    for name, figure in figures.items():
        path = HERE / f"{name}.svg"
        expected = figure.encode("utf-8")
        if not args.check:
            path.write_bytes(expected)
        elif not path.is_file() or path.read_bytes() != expected:
            stale.append(name)
    if stale:
        parser.exit(1, "Regenerate stale charts: " + ", ".join(stale) + "\n")
    print(f"{'Checked' if args.check else 'Generated'} {len(figures)} benchmark charts.")


if __name__ == "__main__":
    main()
