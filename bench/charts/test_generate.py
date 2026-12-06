import subprocess
import sys
import unittest
from pathlib import Path


class ChartTest(unittest.TestCase):
    def test_committed_charts_match_raw_results(self):
        subprocess.run([sys.executable, str(Path(__file__).with_name("generate.py")), "--check"], check=True)
