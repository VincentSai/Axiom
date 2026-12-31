"""Offline acceptance through the evaluation and aggregation commands."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent


class Protocol(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def invoke(self, command, *args):
        out = self.root / "out.json"
        md = self.root / "out.md"
        subprocess.run([sys.executable, HERE / command, *args, "--out-json", out,
                        "--out-md", md], check=True, timeout=180, capture_output=True)
        return json.loads(out.read_text("utf8")), md.read_text("utf8")

    def test_cost_includes_failures_and_reimports_are_idempotent(self):
        def save(i, passed, tokens, **changes):
            row = dict(id="t06", local_pass_at_1=False, local_pass_final=passed,
                       hidden_oracle_passed=passed, total_tokens=tokens, usage_reported=True,
                       budget_exhausted=not passed, repeated_errors=1, strategy_switches=1,
                       history=[dict(error_kind="parse_error")] * 2)
            report = dict(schema_version=2, protocol="t06", suite_name="fixture",
                          timestamp_utc=str(i), is_real_llm=True, engine="openai", model="m",
                          budget_mode="hard-preflight", temperature=0.2, max_steps=4,
                          max_tokens_budget=300, timeout_secs=60, ablation_controls={},
                          results_by_arm={"a": [row]}, secret="sk-do-not-print")
            report.update(changes)
            path = self.root / f"{i}.json"
            path.write_text(json.dumps(report), encoding="utf8")
            return path
        a, b = save(1, True, 100), save(2, False, 200)
        other = save(3, False, None, max_steps=2)
        mock = save(4, True, 20, engine="mock", is_real_llm=False)
        interrupted = save(5, None, None, model="interrupted")
        legacy = save(6, False, 90, schema_version=1)
        report, md = self.invoke("summarize_runs.py", a, b, b, other, mock, interrupted, legacy)
        self.assertNotIn("sk-do-not-print", md + json.dumps(report))
        self.assertEqual(report["duplicates"], 1)
        groups = report["groups"]
        self.assertEqual(len(groups), 5)
        group = next(g for g in groups if g["runs"] == 2)
        self.assertEqual(group["tokens_per_success"], 300)
        self.assertEqual(group["hidden"], [1, 2])
        self.assertEqual(group["repeat"], [2, 4])
        self.assertEqual(group["budget_exhausted"], 1)
        self.assertIn("1/2", md)
        self.assertIn("2/4", md)
        self.assertIn("300", md)
        self.assertEqual(sum(g["interrupted"] for g in groups), 1)
        self.assertTrue(all(g["tokens_per_success"] is None for g in groups if not g["hidden"][0]))

    def test_legacy_provider_error_and_independent_hidden_grade(self):
        path=self.root / "legacy.json"
        path.write_text(json.dumps(dict(engine="openai", is_real_llm=True, results_by_arm={
            "rust-monolith":[dict(id="t06", local_pass_final=False, hidden_oracle_passed=True,
                                  usage_reported=True, total_tokens=0, failure_category="api_error")]
        })),encoding="utf8")
        result,_=self.invoke("summarize_runs.py",path)
        group=result["groups"][0]
        self.assertEqual(group["hidden"],[1,1])
        self.assertIsNone(group["tokens"])
        self.assertIsNone(group["tokens_per_success"])

    @unittest.skipUnless(os.getenv("AXIOM_BIN"), "set AXIOM_BIN to the built CLI")
    def test_t06_shared_limits_and_replay(self):
        def run(*args):
            doc, _ = self.invoke("run_eval.py", "--mode", "t06", "--axiom-bin",
                                 os.environ["AXIOM_BIN"], "--engine", "mock", "--dry-run-mock", *args)
            self.assertFalse(doc["is_real_llm"])
            return [doc["results_by_arm"][f"t06-{key}"][0] for key in ("single", "split")]
        rows = run("--t06-replay", "repeat")
        self.assertEqual([r["steps"] for r in rows], [3, 6])
        for r in rows:
            self.assertTrue(r["hidden_oracle_passed"])
            self.assertEqual(r["repeated_errors"], 1)
            self.assertEqual(r["strategy_switches"], 1)
            self.assertFalse(r["local_pass_at_1"])
        self.assertEqual(rows[0]["hidden_tests_passed"], rows[1]["hidden_tests_passed"])
        for r in run("--t06-replay", "repeat", "--disable-repeat-hints", "--max-steps", "2"):
            self.assertEqual((r["strategy_switches"], r["steps"]), (0, 2))
        for r in run("--t06-replay", "wrong", "--max-steps", "1"):
            self.assertFalse(r["local_pass_final"])
        self.assertEqual([r["steps"] for r in run("--max-tokens-budget", "10")], [0, 0])
        single, split = run("--max-steps", "3")
        self.assertTrue(single["hidden_oracle_passed"])
        self.assertTrue(split["budget_exhausted"])
        self.assertFalse(split["hidden_oracle_passed"])
