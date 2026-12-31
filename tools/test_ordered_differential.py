import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


class Differential(unittest.TestCase):
    def test_reproducible_and_shrinks_fault(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "report.json"
            def run(*args, code=0):
                proc = subprocess.run([sys.executable, Path(__file__).with_name("ordered_differential.py"),
                    "--axiom", os.environ["AXIOM_BIN"], "--cases", "2", "--seed", "617",
                    "--out", path, "--timeout", "120", *args], capture_output=True, timeout=150)
                self.assertEqual(proc.returncode, code, proc.stderr)
                return json.loads(path.read_text("utf8"))
            clean = run()
            self.assertEqual(clean["counts"], {"passed": 2}, clean)
            bad = run("--inject-fault", "--cases", "1", code=1)["cases"][0]
            self.assertEqual(bad["status"], "divergence")
            self.assertLess(len(bad["minimal"]), len(bad["program"]))
            self.assertEqual(bad["program"].split("ensures")[1].split("\n{")[0],
                             bad["minimal"].split("ensures")[1].split("\n{")[0])
            self.assertNotEqual(bad["expected"], bad["observed"]["debug"])
            replay = run("--replay", path, "--inject-fault", code=1)
            self.assertEqual(replay["cases"], [bad])
            self.assertEqual(run("--replay", path)["counts"], {"passed": 1})
