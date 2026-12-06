import re
import subprocess
import sys
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path

CHARTS_DIR = Path(__file__).resolve().parent
DURATION_CHARTS = (
    "overview",
    "resolution",
    "cold-build",
    "binary-reuse",
    "installation",
    "registry-cold",
    "registry-incremental",
    "registry-offline",
    "time-to-proof",
    "scalability",
)
SVG_NS = "{http://www.w3.org/2000/svg}"


class ChartTest(unittest.TestCase):
    def test_committed_charts_match_raw_results(self):
        subprocess.run([sys.executable, str(CHARTS_DIR / "generate.py"), "--check"], check=True)

    def test_chart_standards(self):
        svgs = sorted(CHARTS_DIR.glob("*.svg"))
        self.assertEqual(len(svgs), 17)
        for path in svgs:
            content = path.read_text(encoding="utf-8")
            root = ET.fromstring(content)
            self.assertNotIn("logarithmic", content.lower(), path.name)
            self.assertEqual(root.findall(f".//{SVG_NS}polyline"), [], path.name)
            self.assertIn("data:font/woff2;base64,", content, path.name)
            self.assertIn("font-family:'Inter'", content, path.name)
            self.assertIn("font-weight:500", content, path.name)
            self.assertIn("tabular-nums lining-nums", content, path.name)
            self.assertIn("'tnum' 1,'lnum' 1,'zero' 0", content, path.name)
            self.assertIn("@media(prefers-color-scheme:dark)", content, path.name)

            ticks = [el.text for el in root.findall(f".//{SVG_NS}text") if el.attrib.get("class") == "tick"]
            self.assertTrue(ticks and ticks[0] in ("0", "0%"), f"{path.name}: non-zero origin {ticks[:1]}")

            if path.stem in DURATION_CHARTS:
                values = [el.text for el in root.findall(f".//{SVG_NS}text") if el.attrib.get("class") == "value"]
                self.assertTrue(values, path.name)
                for val in values:
                    self.assertRegex(val, r"^\d[\d,]*\.\d{3} s$", f"{path.name}: bad duration {val!r}")

    def test_small_bars_preserve_exact_linear_proportion(self):
        root = ET.fromstring((CHARTS_DIR / "resolution.svg").read_text(encoding="utf-8"))
        rects = root.findall(f".//{SVG_NS}rect")
        # First bar in resolution.svg is Dorn 8-package lower-only (~0.00427 s on 0..20 s axis, 440 px plot).
        first_width = float(rects[0].attrib["width"])
        self.assertGreater(first_width, 0.0)
        self.assertLess(first_width, 0.2)
