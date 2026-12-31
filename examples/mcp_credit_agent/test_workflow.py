"""Process-level tests for the external agent, stdio verifier and Rust host."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
import os

if __package__:
    from .toolchain import Refused, Toolchain, digest
else:
    from toolchain import Refused, Toolchain, digest

HERE = Path(__file__).resolve().parent


class ToolchainChecks(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.lock = self.root / "lock.json"
        self.cli = self.root / "axiom.exe"
        self.cli.write_bytes(b"cli")

    def pin(self, solver):
        return subprocess.run([sys.executable, HERE / "toolchain.py", "pin", "--axiom", self.cli,
                               "--solver", solver, "--out", self.lock], capture_output=True, timeout=10)

    def test_refuse_chocolatey_shim_at_pin_and_load(self):
        shim = self.root / "Chocolatey" / "BIN" / "Z3.exe"
        shim.parent.mkdir(parents=True)
        shim.write_bytes(b"launcher")
        result = self.pin(shim)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b"solver_is_chocolatey_shim", result.stderr)
        self.assertFalse(self.lock.exists())
        # Old locks may contain the correct hash for the wrong executable.
        files = {name: dict(path=str(path), sha256=digest(path))
                 for name, path in (("axiom", self.cli), ("solver", shim))}
        self.lock.write_text(json.dumps(files), encoding="utf8")
        with self.assertRaisesRegex(Refused, "solver_is_chocolatey_shim"):
            Toolchain(self.lock)

    def test_command_pins_verify_and_checks_both_boundaries(self):
        solver = self.root / "chocolatey" / "lib" / "z3" / "tools" / "z3.exe"
        solver.parent.mkdir(parents=True)
        solver.write_bytes(b"solver")
        result = self.pin(solver)
        self.assertEqual(result.returncode, 0, result.stderr)
        chain = Toolchain(self.lock)
        with chain.command("verify", "demo.ax", "--strict") as (cmd, env):
            self.assertEqual(cmd, [str(self.cli), "verify", "demo.ax", "--strict",
                                   "--pin-solver-sha256", digest(solver)])
            self.assertEqual(env["AXIOM_Z3_PATH"], str(solver))
        with self.assertRaisesRegex(Refused, "solver_pin_mismatch"):
            with chain.command("emit-rust", "demo.ax") as (cmd, env):
                self.assertEqual(cmd, [str(self.cli), "emit-rust", "demo.ax"])
                self.assertEqual(env["AXIOM_Z3_PATH"], str(solver))
                solver.write_bytes(b"changed")
        with self.assertRaisesRegex(Refused, "solver_pin_mismatch"):
            with chain.command("verify", "demo.ax"):
                self.fail("command issued after solver drift")


@unittest.skipUnless(os.getenv("AXIOM_MCP_LOCK"), "set AXIOM_MCP_LOCK to a trusted toolchain lock")
class CreditLoop(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.lock = Path(os.environ["AXIOM_MCP_LOCK"]).resolve()

    def invoke(self, name, *args, code=0):
        run = subprocess.run([sys.executable, HERE / name, "--lock", self.lock, *args],
                             cwd=self.root, capture_output=True, text=True, timeout=120)
        self.assertEqual(run.returncode, code, run.stderr + run.stdout)
        return json.loads(run.stdout)

    def test_bounded_search_stops_on_rejection(self):
        trace = self.root / "failed.json"
        result = self.invoke("agent.py", "--out", trace, "--max-rounds", "1", code=1)
        self.assertEqual(len(result["rounds"]), 1)
        self.assertEqual(result["rounds"][0]["status"], "ContractViolation")
        self.invoke("host.py", "--trace", trace, code=1)

    def test_real_mcp_rejection_repair_and_host(self):
        trace = self.root / "trace.json"
        result = self.invoke("agent.py", "--out", trace)
        self.assertEqual(json.loads(trace.read_text("utf8")), result)
        self.assertEqual(result["mode"], "offline_search")
        rounds = result["rounds"]
        self.assertGreaterEqual(len(rounds), 2)
        self.assertEqual(rounds[0]["status"], "ContractViolation")
        self.assertTrue(any(o["kind"] == "Overflow" for o in rounds[0]["failed_obligations"]))
        self.assertTrue(all(o["counter_example_exact"] for o in rounds[0]["failed_obligations"]))
        self.assertGreater(rounds[-1]["pruned"], 0)
        self.assertEqual(rounds[-1]["status"], "proved")
        self.assertNotEqual(rounds[0]["source_sha256"], rounds[-1]["source_sha256"])
        accepted = self.invoke("host.py", "--trace", trace)
        self.assertEqual(accepted["status"], "accepted")
        self.assertGreaterEqual(accepted["cases"], 6)
        self.assertEqual(accepted["source_sha256"], rounds[-1]["source_sha256"])
        self.assertEqual(accepted["pins"], result["pins"])

    def test_rejected_or_tampered_candidate_never_reaches_acceptance(self):
        trace = self.root / "trace.json"
        candidate = self.root / "candidate.expr"
        candidate.write_text("balance", encoding="utf8")
        result = self.invoke("agent.py", "--candidate", candidate, "--out", trace, code=1)
        self.assertEqual(result["rounds"][0]["status"], "ContractViolation")
        self.assertEqual(result["mode"], "external_expression")
        self.invoke("host.py", "--trace", trace, code=1)
        result["rounds"][0]["failed_obligations"] = []
        result["rounds"][0]["status"] = "proved"
        trace.write_text(json.dumps(result), encoding="utf8")
        self.invoke("host.py", "--trace", trace, code=1)

    def test_external_agent_replay(self):
        original = json.loads((HERE / "observed.json").read_text("utf8"))
        self.assertEqual(original["host"]["source_sha256"], original["rounds"][-1]["source_sha256"])
        for index, expected in enumerate(original["rounds"]):
            candidate = self.root / "agent.expr"
            candidate.write_text(expected["expression"], encoding="utf8")
            trace = self.root / f"replay-{index}.json"
            doc = self.invoke("agent.py", "--candidate", candidate, "--out", trace,
                              code=1 if index == 0 else 0)
            actual = doc["rounds"][0]
            self.assertEqual(actual["status"], expected["status"])
            self.assertEqual(actual["source_sha256"], expected["source_sha256"])
            if index == 0:
                # Solver models can vary. Check the witness, not its spelling.
                failed = actual["failed_obligations"]
                self.assertTrue(failed)
                for item in failed:
                    values = item["counter_example_exact"]
                    b, a, c = (int(values[k]["value"]) for k in ("balance", "amount", "cap"))
                    self.assertTrue(0 <= b <= c and a >= 0 and b + a > c)
        self.assertEqual(self.invoke("host.py", "--trace", trace)["cases"], 500)
        doc["rounds"][-1]["source_sha256"] = "0" * 64
        trace.write_text(json.dumps(doc), encoding="utf8")
        self.assertEqual(self.invoke("host.py", "--trace", trace, code=1)["status"], "source_mismatch")

    def test_evaluation_uses_the_same_pins(self):
        runner = HERE.parent / "benchmark_hole_eval/run_eval.py"
        report = self.root / "report.json"
        command = [sys.executable, runner, "--mode", "ab", "--engine", "mock", "--dry-run-mock",
                   "--arms", "axiom-hole", "--task", "t03_safe_capped_credit", "--out-json", report,
                   "--out-md", self.root / "report.md", "--toolchain-lock"]
        process = subprocess.run([*command, self.lock], cwd=self.root, capture_output=True, timeout=90)
        self.assertEqual(process.returncode, 0, process.stderr)
        doc = json.loads(report.read_text("utf8"))
        config = json.loads(self.lock.read_text("utf8"))
        self.assertEqual(doc["toolchain_pins"], {k: config[k]["sha256"] for k in ("axiom", "solver")})
        self.assertTrue(doc["results_by_arm"]["axiom-hole"][0]["hidden_oracle_passed"])
        config["solver"]["sha256"] = "0" * 64
        invalid = self.root / "bad-lock.json"
        invalid.write_text(json.dumps(config), encoding="utf8")
        rejected = subprocess.run([*command, invalid], cwd=self.root, capture_output=True, timeout=10)
        self.assertNotEqual(rejected.returncode, 0)
        self.assertIn(b"solver_pin_mismatch", rejected.stderr)

    def test_pins_are_mandatory(self):
        for name in ("axiom", "solver"):
            pins = json.loads(Path(os.environ["AXIOM_MCP_LOCK"]).read_text("utf8"))
            pins[name]["sha256"] = "0" * 64
            self.lock = self.root / "bad.json"
            self.lock.write_text(json.dumps(pins), encoding="utf8")
            error = self.invoke("agent.py", "--out", self.root / "none.json", code=1)
            self.assertEqual(error["status"], name + "_pin_mismatch")
            self.assertFalse((self.root / "none.json").exists())
