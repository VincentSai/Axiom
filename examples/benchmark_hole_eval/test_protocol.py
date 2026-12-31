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

    def write_report(self, name, rows, arm="axiom-hole", **fields):
        path = self.root / f"{name}.json"
        path.write_text(json.dumps(dict(results_by_arm={arm: rows}, **fields)), encoding="utf8")
        return path

    def test_rejection_kinds_and_unstructured_cli_errors(self):
        cases = [
            (dict(error_kind="candidate_contains_hole", failure_kind="axiom_rejected"), "candidate_contains_hole"),
            (dict(failure_kind="unresolved_hole"), "unresolved_hole"),
            (dict(failure_kind="insufficient_evidence"), "insufficient_evidence"),
            (dict(failure_kind="other"), "other"),
            (dict(status="PROVISIONAL"), "insufficient_evidence"),
            (dict(status="REJECTED", failure_kind="private diagnostic"), "axiom_rejected"),
            (dict(status="CLI_ERROR_-1"), "cli_timeout"),
            (dict(status="CLI_ERROR_1"), "cli_error"),
        ]
        rows = [dict(id=str(i), hidden_oracle_passed=False, history=[step],
                     failure_category="axiom_parse_type_or_effect_error" if kind.startswith("cli_") else "axiom_rejected")
                for i, (step, kind) in enumerate(cases)]
        result, md = self.invoke("summarize_runs.py", self.write_report("steps", rows))
        groups = sorted(result["groups"], key=lambda group: group["task"])
        self.assertEqual([g["rounds"][0]["result_class"] for g in groups], [kind for _, kind in cases])
        self.assertNotIn("private diagnostic", md + json.dumps(result))

    def test_legacy_preflight_requires_known_usage_and_mode(self):
        row = dict(id="fixture", hidden_oracle_passed=False, total_tokens=10, usage_reported=True,
                   failure_category="token_budget_exhausted")
        paths = [HERE / "ablation_gpt4omini_t01_hard_preflight.json"]
        paths.append(self.write_report("current", [dict(row, id="current")], is_real_llm=True,
                                       max_tokens_budget=20, budget_mode="hard-preflight", schema_version=3))
        for name, mode, changes in [
            ("soft", "soft-between-steps", {}), ("unspecified", None, {}),
            ("missing", "hard-preflight", {"usage_reported": False}),
            ("exact", "hard-preflight", {"total_tokens": 20})]:
            paths.append(self.write_report(name, [dict(row, id=name, **changes)], is_real_llm=True,
                                           max_tokens_budget=20, budget_mode=mode))
        report, md = self.invoke("summarize_runs.py", *paths)
        groups = {g["task"]: g for g in report["groups"]}
        hard = groups.pop("t01_ns_settlement")
        self.assertEqual(hard["tokens"], 27615)
        self.assertEqual(hard["budget_counts"], {"preflight_blocked": 1})
        self.assertEqual(hard["result_counts"], {"preflight_blocked": 1})
        self.assertIn("preflight_blocked", md)
        self.assertEqual(groups["missing"]["budget_counts"], {"unknown_usage": 1})
        self.assertEqual(groups["exact"]["budget_counts"], {"at_limit": 1})
        for g in groups.values():
            self.assertNotIn("preflight_blocked", g["budget_counts"])
            self.assertEqual(g["result_counts"], {"token_budget_exhausted": 1})

    def test_unknown_metadata_is_not_a_confirmed_observation(self):
        row = dict(id="fixture", hidden_oracle_passed=False, usage_reported=True, total_tokens=10)
        settings = dict(is_real_llm=True, budget_mode="hard-preflight",
                        ablation_controls=dict(disable_mul_div_floor_hint=False, forbid_mul_div_floor=False))
        paths = [self.write_report("missing", [dict(row, id="missing")], "future", **settings)]
        for name, value in [("invalid", "20"), ("negative", -1), ("zero", 0), ("unlimited", None)]:
            paths.append(self.write_report(name, [dict(row, id=name)], "rust-future",
                                           max_tokens_budget=value, **settings))
        paths.append(self.write_report("unclassified", [dict(row, id="unclassified")]))
        paths.append(self.write_report("unknown", [
            dict(row, id="unknown", token_source="unknown"),
            dict(row, id="conflict", prompt_tokens=8, completion_tokens=7),
            dict(row, id="partial", history=[dict(usage_reported=False)])], **settings))
        result, _ = self.invoke("summarize_runs.py", *paths)
        groups = {g["task"]: g for g in result["groups"]}
        for name in ("unknown", "unclassified", "conflict", "partial"):
            group = groups.pop(name)
            self.assertIsNone(group["tokens"])
            self.assertEqual(group["rounds"][0]["token_source"], "unknown")
        unlimited = groups.pop("unlimited")
        self.assertEqual(unlimited["budget_method"], "unlimited")
        self.assertEqual(unlimited["budget_counts"], {"unlimited": 1})
        for g in groups.values():
            self.assertIsNone(g["max_tokens"])
            self.assertIsNone(g["budget_exhausted"])
            self.assertEqual(g["budget_method"], "unknown")
            self.assertEqual(g["budget_counts"], {"unknown_budget": 1})
            self.assertEqual(g["execution_mode"], "unknown")
            self.assertEqual(g["mul_div_floor"], "unknown")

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

    def test_historical_execution_budget_and_joint_ablation(self):
        doc, md = self.invoke("summarize_runs.py", HERE/"ablation_gpt4omini_no_muldiv.json",
                              HERE/"results_ab_gpt_4o_mini_chatanywhere_upgraded.json")
        joint = [g for g in doc["groups"] if g["mul_div_floor"] == "joint_ablation"]
        self.assertEqual(len(joint), 8)
        self.assertIn("joint_ablation", md)
        t08 = next(g for g in joint if g["task"].startswith("t08_"))
        self.assertEqual(t08["execution_mode"], "sequential_holes")
        self.assertIn("sequential_holes", md)
        over = next(g for g in doc["groups"] if g["arm"] == "rust-monolith"
                    and g["task"].startswith("t01_"))
        self.assertEqual(over["budget_counts"], {"over_budget": 1})
        self.assertEqual(over["tokens"], 41655)
        self.assertIn("over_budget", md)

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
        blocked = run("--max-tokens-budget", "10")
        self.assertEqual([r["steps"] for r in blocked], [0, 0])
        for row in blocked:
            self.assertGreater(row["blocked_prompt_estimate"], 10)
            self.assertEqual(row["budget_status"], "preflight_blocked")
            self.assertEqual(row["token_source"], "no_request")
        single, split = run("--max-steps", "3")
        self.assertTrue(single["hidden_oracle_passed"])
        self.assertTrue(split["budget_exhausted"])
        self.assertFalse(split["hidden_oracle_passed"])
