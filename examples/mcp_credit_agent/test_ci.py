"""Offline regressions for the shared MCP job guards."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

if __package__:
    from .toolchain import digest, freeze
else:
    from toolchain import digest, freeze

ROOT = Path(__file__).resolve().parents[2]

# Exercise discovery in a fresh interpreter, isolated from the outer job's
# loaded tests and lock. Only this process trusts the inert solver fixture.
DRIVER = """
import sys
sys.path.insert(0, sys.argv[1])
from tools.mcp_verify import ci
ci.Z3[sys.platform] = sys.argv[2]
with ci.locked_tools():
    ci.run_tests("suite", set(sys.argv[3:]))
"""

PASSING = """
import os
import sys
import unittest

class Probe(unittest.TestCase):
    def test_ok(self):
        print(__file__)
        print(os.environ["AXIOM_MCP_LOCK"], file=sys.stderr)
"""
REQUIRED = "test_probe.Probe.test_ok"


class JobGuards(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.test_file = self.root / "suite/test_probe.py"
        self.test_file.parent.mkdir()
        suffix = ".exe" if os.name == "nt" else ""
        cli = self.root / f"target/release/axiom{suffix}"
        cli.parent.mkdir(parents=True)
        cli.write_bytes(b"cli")
        solver = self.root / f"z3{suffix}"
        solver.write_bytes(b"solver")
        self.lock = self.root / "mcp.lock.json"
        pins = {"axiom": freeze(cli, "axiom"), "solver": freeze(solver, "solver")}
        self.solver_pin = pins["solver"]["sha256"]
        self.lock.write_text(json.dumps(pins), encoding="utf8")
        self.env = dict(os.environ, RUNNER_TEMP=str(self.root), AXIOM_MCP_LOCK_SHA256=digest(self.lock))
        for key in ("AXIOM_MCP_LOCK", "AXIOM_BIN", "AXIOM_Z3_PATH"):
            self.env.pop(key, None)

    def run_suite(self, *required, error=None):
        result = subprocess.run([sys.executable, "-I", "-c", DRIVER, ROOT, self.solver_pin, *required],
                                cwd=self.root, env=self.env, capture_output=True, text=True, timeout=15)
        output = result.stdout + result.stderr
        self.assertNotIn(self.root.name, output)
        self.assertNotIn(str(ROOT), output)
        self.assertEqual(result.returncode, int(error is not None), output)
        if error:
            self.assertIn(error, result.stderr)
        return result.stdout

    def test_build_lock_checked_before_and_after_suite(self):
        self.test_file.write_text(PASSING + """
        with open("mcp.lock.json", "ab") as lock:
            lock.write(b" ")
""", encoding="utf8")
        original = self.lock.read_bytes()
        self.lock.unlink()
        self.assertEqual(self.run_suite(REQUIRED, error="FileNotFoundError"), "")
        self.lock.write_bytes(original + b" ")
        self.assertEqual(self.run_suite(REQUIRED, error="original build lock"), "")
        self.lock.write_bytes(original)
        self.assertIn("passed 1/1", self.run_suite(REQUIRED, error="lock changed during the run"))

    def test_discovery_requires_complete_success(self):
        failure = "Offline regression suite failed or incomplete"
        self.assertIn("passed 0/0", self.run_suite(error=failure))
        self.test_file.write_text(PASSING, encoding="utf8")
        self.assertIn("passed 1/1", self.run_suite(REQUIRED))
        missing = "test_probe.Probe.test_missing"
        log = self.run_suite(REQUIRED, missing, error=failure)
        self.assertIn("passed 1/1", log)
        self.assertIn(f"Required test did not pass: {missing}", log)

        # The required test passes, but a newly discovered test must pass too.
        self.test_file.write_text(PASSING + """
    def test_extra(self):
        self.skipTest(__file__)
""", encoding="utf8")
        self.assertIn("passed 1/2, skipped 1", self.run_suite(REQUIRED, error=failure))
