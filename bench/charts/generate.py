"""Generate or check the public SVG figures against the committed samples."""

import argparse
import json
from pathlib import Path
from statistics import median
from xml.sax.saxutils import escape


HERE = Path(__file__).resolve().parent
RESULTS = HERE.parent / "results"
COMPARE = "compare/2026-12-05-linux-x86_64.json"
SOLVER = "solver/2026-12-05-linux-x86_64-solver-final.json"
TOOLS = {"dorn": "Dorn", "conan": "Conan", "vcpkg": "vcpkg", "spack": "Spack"}
SOLVERS = {
    "auto": "Dorn",
    "pubgrub": "PubGrub",
    "resolvo": "Resolvo",
    "clingo": "Clingo",
    "rc2": "RC2",
}
FEASIBILITY_SOLVERS = {"pubgrub", "resolvo"}
NO_OPTIMALITY_PROOF = "No optimality proof (feasibility solver)"
SIZES = (8, 24, 64)
SOLVER_SIZES = (250, 1000, 4000)
MIB = 1024**2

WIDTH = 720
PAD_X = 24
LEFT = 136
RIGHT = 576
PLOT_WIDTH = RIGHT - LEFT
ROW_H = 28
BAR_H = 14
BAR_OFFSET_Y = (ROW_H - BAR_H) // 2
VALUE_GAP = 8

# Inter 4.1 Medium (SIL OFL 1.1), subsetted to ASCII + chart punctuation with
# tabular lining plain-zero numerals mapped in cmap and kern/tnum retained.
INTER_MEDIUM_WOFF2_B64 = (
    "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"
    "digXhxOXEU59wJzczR+NJKI8gkb7tRxwHA=="
)

STYLES = (
    "@font-face{"
    "font-family:'Inter';font-style:normal;font-weight:500;"
    f"src:url(data:font/woff2;base64,{INTER_MEDIUM_WOFF2_B64}) format('woff2');}}"
    "svg{"
    "font-family:'Inter',-apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif;"
    "font-weight:500;"
    "font-variant-numeric:tabular-nums lining-nums;"
    "font-feature-settings:'tnum' 1,'lnum' 1,'zero' 0;}"
    "text{fill:#18212b;}"
    ".title{font-size:19px;}"
    ".subtitle{fill:#57606a;font-size:12.5px;}"
    ".group{font-size:13px;}"
    ".label{font-size:13px;}"
    ".value{font-size:12.5px;}"
    ".status{fill:#57606a;font-size:12.5px;}"
    ".tick,.unit,.note{fill:#57606a;font-size:11.5px;}"
    ".grid{stroke:#d0d7de;stroke-opacity:.55;stroke-width:1;}"
    ".baseline{stroke:#8c959f;stroke-opacity:.8;stroke-width:1;}"
    ".bar-0{fill:#0b8a82;}"
    ".bar-1{fill:#6e7f91;}"
    ".bar-2{fill:#828e9b;}"
    ".bar-3{fill:#96a0ab;}"
    ".bar-4{fill:#a8b0b9;}"
    ".bar-secondary{opacity:.42;}"
    "@media(prefers-color-scheme:dark){"
    "text{fill:#f0f3f6;}"
    ".subtitle,.status,.tick,.unit,.note{fill:#9eaab8;}"
    ".grid{stroke:#3b444f;stroke-opacity:.55;}"
    ".baseline{stroke:#7d8997;stroke-opacity:.85;}"
    ".bar-0{fill:#1eb5aa;}"
    ".bar-1{fill:#7c8fa3;}"
    ".bar-2{fill:#6b7a8a;}"
    ".bar-3{fill:#5d6a78;}"
    ".bar-4{fill:#515c69;}}"
)


def text(x, y, value, cls="", anchor="start"):
    cls_attr = f' class="{cls}"' if cls else ""
    anchor_attr = f' text-anchor="{anchor}"' if anchor != "start" else ""
    return f'<text x="{x}" y="{y}"{cls_attr}{anchor_attr}>{escape(str(value))}</text>'


def line(x1, y1, x2, y2, cls="grid"):
    return f'<line class="{cls}" x1="{x1}" y1="{y1}" x2="{x2}" y2="{y2}"/>'


def rect(x, y, width, cls):
    return f'<rect x="{x:.2f}" y="{y}" width="{width:.2f}" height="{BAR_H}" class="{cls}"/>'


def fmt_seconds(value):
    return f"{value:,.3f} s"


def fmt_mib(value):
    return f"{value:,.2f} MiB"


def fmt_storage(cache, prefix):
    return f"{cache:,.2f} + {prefix:,.2f} MiB"


def fmt_percent(value):
    return f"{value:.1f}%"


def fmt_int(value):
    return f"{round(value):,}"


def fmt_tick(tick, ticks, suffix=""):
    if tick == 0:
        return f"0{suffix}"
    decimals = max(
        (len(f"{t:.6f}".rstrip("0").split(".")[1]) for t in ticks if isinstance(t, float) and not t.is_integer()),
        default=0,
    )
    if decimals:
        return f"{tick:,.{decimals}f}{suffix}"
    return f"{int(tick):,}{suffix}"


def svg(title, subtitle, height, elements):
    header = [
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {WIDTH} {height}" role="img" aria-labelledby="title desc">',
        f'<title id="title">{escape(title)}</title>',
        f'<desc id="desc">{escape(subtitle)}</desc>',
        f"<style>{STYLES}</style>",
        text(PAD_X, 32, title, "title"),
        text(PAD_X, 52, subtitle, "subtitle"),
    ]
    return "\n".join([*header, *elements, "</svg>", ""])


def bars(title, subtitle, unit, panels, *, ticks=None, formatter=fmt_seconds, tick_suffix="", note=None):
    """Render a horizontal bar chart with linear, zero-based axes.

    Each panel is (group_title, rows) when ticks are shared, or
    (group_title, rows, panel_ticks) when each panel has its own zero-based axis.
    Each row is (label, value_or_status, color_index) or
    (label, primary_value, color_index, secondary_value).
    """
    elements = []
    y = 76
    for panel_index, panel in enumerate(panels):
        if len(panel) == 3:
            group, rows, panel_ticks = panel
        else:
            group, rows = panel
            panel_ticks = ticks
        assert panel_ticks is not None and panel_ticks[0] == 0 and len(panel_ticks) >= 2
        axis_max = panel_ticks[-1]
        if group:
            elements.append(text(PAD_X, y + 13, group, "group"))
            y += 22
        top = y
        bottom = top + len(rows) * ROW_H
        for tick in panel_ticks:
            at = round(LEFT + PLOT_WIDTH * (tick / axis_max), 2)
            elements.append(line(at, top, at, bottom, "baseline" if tick == 0 else "grid"))
            elements.append(text(at, bottom + 16, fmt_tick(tick, panel_ticks, tick_suffix), "tick", "middle"))
        for name, value, color_idx, *extra in rows:
            elements.append(text(PAD_X, y + 18.5, name, "label"))
            if isinstance(value, str):
                elements.append(text(LEFT + VALUE_GAP, y + 18.5, value, "status"))
            else:
                parts = (value, *extra)
                total = sum(parts)
                assert all(v >= 0 for v in parts) and total <= axis_max
                cursor = float(LEFT)
                for idx, part in enumerate(parts):
                    width = PLOT_WIDTH * (part / axis_max)
                    if part > 0:
                        cls = f"bar-{color_idx}" if idx == 0 else f"bar-{color_idx} bar-secondary"
                        elements.append(rect(cursor, y + BAR_OFFSET_Y, width, cls))
                    cursor += width
                display = formatter(*parts)
                elements.append(text(round(cursor + VALUE_GAP, 2), y + 18.5, display, "value"))
            y += ROW_H
        y = bottom + 36 if panel_index < len(panels) - 1 else bottom + 34
    elements.append(text((LEFT + RIGHT) // 2, y, unit, "unit", "middle"))
    if note:
        y += 20
        elements.append(text(PAD_X, y, note, "note"))
    return svg(title, subtitle, y + 18, elements)


def table_value(entry, key, divisor=1, missing="Not measured"):
    values = [r[key] for r in entry.get("samples", []) if r.get(key) is not None and "rejected" not in r]
    if values:
        return median(values) / divisor
    status = entry.get("status", "")
    if status.startswith("skipped:"):
        return "Unsupported"
    if status.startswith("rejected"):
        return "Version conflict"
    return missing


def indexed_rows(names, values):
    return [(name, value, idx) for idx, (name, value) in enumerate(zip(names.values(), values))]


def manager_figures(data):
    resolution = {(r["workload"], r["tool"]): r for r in data["resolve"]["entries"]}
    build = {r["tool"]: r for r in data["build"]["entries"]}
    lower = [f"{size} / lower-only" for size in ("small", "medium", "large")]
    bounded = [w.replace("lower-only", "bounded") for w in lower]
    subtitle = "Linux x86-64 · production CLIs"

    figures = {
        "overview": bars(
            "Package manager performance",
            subtitle + " · median wall time",
            "Median wall time (s)",
            [
                (
                    "Resolve · 64 packages, lower-only",
                    indexed_rows(TOOLS, [table_value(resolution[(lower[-1], t)], "seconds") for t in TOOLS]),
                    (0, 5, 10, 15, 20),
                ),
                (
                    "Cold build · zlib, fmt, LZ4",
                    indexed_rows(TOOLS, [table_value(build[t], "cold_seconds") for t in TOOLS]),
                    (0, 10, 20, 30),
                ),
                (
                    "Binary cache reuse · same libraries",
                    indexed_rows(TOOLS, [table_value(build[t], "reuse_seconds") for t in TOOLS]),
                    (0, 0.5, 1.0, 1.5, 2.0),
                ),
            ],
            formatter=fmt_seconds,
            note="Lower is faster · linear zero-based scale per panel",
        ),
        "resolution": bars(
            "Dependency resolution",
            "Lower-only graphs · Linux x86-64 · five trials per cell",
            "Median wall time (s)",
            [
                (
                    f"{size} packages · lower-only",
                    indexed_rows(TOOLS, [table_value(resolution[(w, t)], "seconds") for t in TOOLS]),
                )
                for size, w in zip(SIZES, lower)
            ],
            ticks=(0, 5, 10, 15, 20),
            formatter=fmt_seconds,
        ),
        "resolution-memory": bars(
            "Peak memory during resolution",
            "64 packages · Linux x86-64 · five trials per cell",
            "Median peak RSS (MiB)",
            [
                (
                    label,
                    indexed_rows(TOOLS, [table_value(resolution[(w, t)], "peak_rss_bytes", MIB) for t in TOOLS]),
                )
                for label, w in [("Lower-only", lower[-1]), ("Bounded · successful resolutions only", bounded[-1])]
            ],
            ticks=(0, 200, 400, 600, 800, 1000),
            formatter=fmt_mib,
        ),
        "cold-build": bars(
            "Cold build",
            "zlib, fmt, LZ4 · Linux x86-64 · three trials",
            "Median wall time (s)",
            [("", indexed_rows(TOOLS, [table_value(build[t], "cold_seconds") for t in TOOLS]))],
            ticks=(0, 10, 20, 30),
            formatter=fmt_seconds,
        ),
        "binary-reuse": bars(
            "Binary cache reuse",
            "zlib, fmt, LZ4 · Linux x86-64 · three trials",
            "Median wall time (s)",
            [("", indexed_rows(TOOLS, [table_value(build[t], "reuse_seconds") for t in TOOLS]))],
            ticks=(0, 0.5, 1.0, 1.5, 2.0),
            formatter=fmt_seconds,
        ),
        "installation": bars(
            "Installation / deployment",
            "zlib, fmt, LZ4 · Linux x86-64 · three trials",
            "Median wall time (s)",
            [(
                "",
                indexed_rows(
                    TOOLS,
                    [table_value(build[t], "install_seconds", missing="Not measured separately") for t in TOOLS],
                ),
            )],
            ticks=(0, 0.5, 1.0, 1.5),
            formatter=fmt_seconds,
        ),
        "storage": bars(
            "Cache and installation storage",
            "zlib, fmt, LZ4 · Linux x86-64 · three trials",
            "Median logical size (MiB · cache + prefix)",
            [(
                "",
                [
                    (
                        name,
                        table_value(build[t], "storage_bytes", MIB),
                        idx,
                        table_value(build[t], "prefix_bytes", MIB),
                    )
                    for idx, (t, name) in enumerate(TOOLS.items())
                ],
            )],
            ticks=(0, 20, 40, 60, 80),
            formatter=fmt_storage,
        ),
    }

    fixtures = data["resolve"]["entries"] + data["ecosystem"]["entries"]
    for kind in ("lower-only", "bounded"):
        assert sum(kind in r["workload"] and r["tool"] == "dorn" for r in fixtures) == 4
    success_panels = []
    for kind, heading in [("lower-only", "Lower-only · four fixtures"), ("bounded", "Bounded · four fixtures")]:
        values = []
        for tool in TOOLS:
            runs = [r for r in fixtures if kind in r["workload"] and r["tool"] == tool]
            solved = sum(any("version_distance" in s for s in r.get("samples", [])) for r in runs)
            if not any(r.get("samples") for r in runs):
                values.append("Unsupported")
            elif not solved and all(r.get("status", "").endswith("version conflict") for r in runs):
                values.append("0.0% (version conflicts)")
            else:
                values.append(100 * solved / len(runs))
        success_panels.append((heading, indexed_rows(TOOLS, values)))
    figures["resolution-success"] = bars(
        "Dependency resolution success",
        "Seeded and extracted graphs",
        "Fixtures with a valid solution (%)",
        success_panels,
        ticks=(0, 25, 50, 75, 100),
        formatter=fmt_percent,
        tick_suffix="%",
    )

    registry = data["git-registry"]["entries"]
    for slug, title, rows in [
        ("registry-cold", "Cold Git synchronization", registry[:2]),
        ("registry-incremental", "Incremental Git synchronization", registry[2:3]),
        ("registry-offline", "Offline Git resolution", registry[3:]),
    ]:
        figures[slug] = bars(
            title,
            "Local Git transport · Linux x86-64 · five trials",
            "Median wall time (s)",
            [(r["workload"], [("Dorn", table_value(r, "seconds"), 0)]) for r in rows],
            ticks=(0, 0.05, 0.10, 0.15),
            formatter=fmt_seconds,
        )
    return figures


def solver_figures(data):
    graphs = data["graphs"]
    cells = [(g, next(b["solvers"] for b in g["budgets"] if b["seconds"] == 5)) for g in graphs]
    trials = {s: [(g, r) for g, cell in cells for r in cell[s]] for s in SOLVERS}
    scope = f"{len(graphs)} graphs · {data['repeat']} trials per graph · 5 s budget"
    timeouts = [
        f"{SOLVERS[s]}: {n}"
        for s, rows in trials.items()
        if (n := sum(r["status"] == "timeout" for _, r in rows))
    ]
    timeout_note = "Timeouts · " + "; ".join(timeouts) if timeouts else "No timeouts"

    figures = {}
    for slug, title, predicate in [
        ("optimal-rate", "Optimal solution rate", lambda g, r: r.get("objective") == g["reference"]["objective"]),
        ("proof-rate", "Proven optimality rate", lambda g, r: r["proven_optimal"]),
    ]:
        values = [
            NO_OPTIMALITY_PROOF
            if slug == "proof-rate" and solver in FEASIBILITY_SOLVERS
            else 100 * sum(predicate(g, r) for g, r in rows) / len(rows)
            for solver, rows in trials.items()
        ]
        figures[slug] = bars(
            title,
            scope + " · timeouts count in denominator",
            "Share of trials (%)",
            [("", indexed_rows(SOLVERS, values))],
            ticks=(0, 25, 50, 75, 100),
            formatter=fmt_percent,
            tick_suffix="%",
            note=timeout_note,
        )

    gaps = []
    for graph, cell in cells:
        if graph["packages"] != 4000:
            continue
        values = []
        for solver in SOLVERS:
            samples = [r["miss_gap"] for r in cell[solver] if r["miss_gap"] is not None]
            values.append(median(samples) if samples else "Timeout · no measured gap")
        gaps.append((graph["name"], indexed_rows(SOLVERS, values)))
    figures["optimality-gap"] = bars(
        "Optimality gap at 4,000 packages",
        "Median compile-miss gap · 5 s budget · feasible results only",
        "Compile-miss cost above proven optimum",
        gaps,
        ticks=(0, 40000, 80000, 120000, 160000),
        formatter=fmt_int,
    )

    proof_time = []
    for solver, rows in trials.items():
        times = [r["wall_seconds"] for _, r in rows if r["proven_optimal"]]
        proof_time.append(
            NO_OPTIMALITY_PROOF if solver in FEASIBILITY_SOLVERS else median(times) if times else "No proof"
        )
    figures["time-to-proof"] = bars(
        "Time to proven optimality",
        scope + " · proof trials only",
        "Median wall time (s)",
        [("", indexed_rows(SOLVERS, proof_time))],
        ticks=(0, 0.5, 1.0, 1.5),
        formatter=fmt_seconds,
        note=timeout_note,
    )

    figures["solver-memory"] = bars(
        "Solver peak memory",
        scope + " · includes timeouts",
        "Median peak RSS (MiB)",
        [(
            "",
            indexed_rows(
                SOLVERS,
                [
                    median(r["peak_rss_bytes"] for _, r in rows if r.get("peak_rss_bytes") is not None) / MIB
                    for rows in trials.values()
                ],
            ),
        )],
        ticks=(0, 50, 100, 150, 200),
        formatter=fmt_mib,
        note=timeout_note,
    )

    figures["scalability"] = bars(
        "Solver scalability",
        "Dorn · five synthetic graph families · 5 s budget",
        "Median wall time (s)",
        [(
            "",
            [
                (
                    f"{size:,} packages",
                    median(
                        r["wall_seconds"]
                        for g, r in trials["auto"]
                        if g["packages"] == size and "provenance" not in g
                    ),
                    0,
                )
                for size in SOLVER_SIZES
            ],
        )],
        ticks=(0, 1, 2, 3, 4),
        formatter=fmt_seconds,
    )
    return figures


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
