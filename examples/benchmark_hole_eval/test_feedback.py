"""Capture the actual repair prompts via the offline evaluation command."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


HERE = Path(__file__).resolve().parent


@unittest.skipUnless(os.getenv("AXIOM_BIN"), "set AXIOM_BIN to the built CLI")
class Feedback(unittest.TestCase):
    def replay(self, script, *options, task_id="t03_safe_capped_credit"):
        with tempfile.TemporaryDirectory() as td:
            path = Path(td) / "script.json"
            report = Path(td) / "run.json"
            md = report.with_suffix(".md")
            path.write_text(json.dumps(script), encoding="utf8")
            result = subprocess.run([
                sys.executable, HERE / "run_eval.py", "--mode", "ab", "--arms", "axiom-hole",
                "--engine", "mock", "--dry-run-mock", "--task", task_id,
                "--axiom-bin", os.environ["AXIOM_BIN"], "--replay-candidates", path,
                "--max-steps", str(len(script)), "--out-json", report, "--out-md", md, *options,
            ], capture_output=True, timeout=180)
            self.assertEqual(result.returncode, 0, result.stderr)
            doc = json.loads(report.read_text("utf8"))
            row, = doc["results_by_arm"]["axiom-hole"]
            return doc, row, md.read_text("utf8")

    def test_compact_repair_uses_the_same_credit_failures_and_reproves(self):
        credit = ["deposit", None]
        runs = []
        for mode in ("full", "compact"):
            opts = [] if mode == "full" else ["--feedback-mode", mode]
            doc, row, md = self.replay(credit, "--round-id", "credit-round", *opts)
            self.assertEqual(doc["schema_version"], 5)
            self.assertEqual((doc["feedback_mode"], row["feedback_mode"]), (mode, mode))
            self.assertIsNone(doc["price_input_per_1m"])
            self.assertIsNone(doc["price_output_per_1m"])
            self.assertEqual((row["repair_calls"], row["model_calls"], row["strict_submissions"]), (1, 2, 2))
            first, repair = row["history"]
            self.assertIsNone(first["feedback_mode"])
            self.assertEqual(first["feedback_bytes"], 0)
            self.assertEqual(repair["feedback_mode"], mode)
            for h in (first, repair):
                self.assertEqual(h["prompt_bytes"], len((h["system_prompt"] + h["user_prompt"]).encode()))
            self.assertEqual(row["prompt_bytes"], first["prompt_bytes"] + repair["prompt_bytes"])
            self.assertEqual(row["repair_prompt_bytes"], repair["prompt_bytes"])
            self.assertGreater(repair["feedback_bytes"], 0)
            self.assertEqual(row["feedback_bytes"], repair["feedback_bytes"])
            self.assertIn(str(row["repair_prompt_bytes"]), md)
            self.assertIn(mode, md)
            failure = row["first_failure"]
            self.assertEqual((failure["call"], failure["hole_id"], failure["kind"], failure["source"]),
                             (1, "t03_capped_credit_impl", "smt_counterexample", "pool_submit"))
            self.assertEqual(failure["candidate_digest"], hashlib.sha256(b"deposit").hexdigest())
            self.assertRegex(failure["diagnostic_digest"], r"^[0-9a-f]{64}$")
            prompt = repair["user_prompt"]
            for item in ["safe_capped_credit", "?t03_capped_credit_impl", "result <= max_cap",
                         "safe_capped_credit::ensures_0", "safe_capped_credit::ensures_1",
                         "EnsuresClause", "Int"]:
                self.assertIn(item, prompt)
            self.assertTrue(row["local_pass_final"] and row["hidden_oracle_passed"])
            self.assertEqual(row["token_source"], "estimate")
            runs.append(row)
        full, compact = runs
        self.assertEqual(full["first_failure"], compact["first_failure"])
        self.assertEqual(full["history"][0]["user_prompt"], compact["history"][0]["user_prompt"])
        self.assertLess(compact["repair_prompt_bytes"], full["repair_prompt_bytes"])
        self.assertLess(compact["feedback_bytes"], full["feedback_bytes"])

    def test_null_replays_distinguish_reference_answers_without_disclosing_them(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            (root / "keep.ax").write_text("fn keep(x: Int) -> Int ensures { result == x, } { ?keep_x }", encoding="utf8")
            (root / "oracle.rs").write_text("#[test] fn check() { assert_eq!(keep(1), 1); }", encoding="utf8")
            manifest = root / "tasks.json"
            runs = []
            for ref in ("x + 0", "x - 0"):
                task = dict(id="keep", file="keep.ax", target_function="keep", hole_id="keep_x",
                            hidden_oracle="oracle.rs", reference_expr=ref)
                manifest.write_text(json.dumps({"tasks": [task]}), encoding="utf8")
                doc, row, md = self.replay(["true", None], "--tasks-json", manifest,
                                           "--round-id", "one", task_id="keep")
                self.assertTrue(row["hidden_oracle_passed"])
                self.assertNotIn(ref, json.dumps(doc) + md)
                runs.append(row)
            self.assertEqual(runs[0]["first_failure"], runs[1]["first_failure"])
            self.assertNotEqual(runs[0]["task_digest"], runs[1]["task_digest"])

    def test_multiple_exact_models_survive_redaction_in_both_modes(self):
        secret = "sk-private-credential-1234567890"
        unsafe = "if balance + deposit >= max_cap { max_cap } else { balance + deposit }"
        for mode in ("full", "compact"):
            doc, row, md = self.replay(["deposit", unsafe + " // " + secret, "false"], "--feedback-mode", mode)
            self.assertNotIn(secret, json.dumps(doc) + md)
            final = row["history"][-1]
            prompt = final["user_prompt"]
            self.assertIn("[REDACTED]", prompt)
            self.assertEqual(final["prompt_bytes"], len((final["system_prompt"] + prompt).encode()))
            models = json.loads(next(line.removeprefix("Confirmed witnesses ")
                                     for line in prompt.splitlines() if line.startswith("Confirmed witnesses ")))
            cap = next(m for m in models if m["id"] == "safe_capped_credit::ensures_1")
            self.assertGreater(int(cap["inputs"]["deposit"]["value"]), int(cap["inputs"]["max_cap"]["value"]))
            overflow = next(m for m in models if m["kind"] == "Overflow")
            b, d = (overflow["inputs"][key] for key in ("balance", "deposit"))
            self.assertEqual((b["kind"], d["kind"]), ("Int", "Int"))
            self.assertGreater(int(b["value"]) + int(d["value"]), 9223372036854775807)

    def test_empty_oracle_cannot_be_scored_as_a_proof_failure_or_host_success(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            (root / "constant.ax").write_text(
                "fn constant() -> Int ensures { result == 0 } { ?body }", encoding="utf8")
            (root / "oracle.rs").write_text("", encoding="utf8")
            manifest = root / "tasks.json"
            manifest.write_text(json.dumps({"tasks": [dict(id="empty", target_function="constant",
                file="constant.ax", hole_id="body", hidden_oracle="oracle.rs", reference_expr="0")]}), encoding="utf8")
            doc, row, _ = self.replay(["0"], "--tasks-json", manifest, task_id="empty")
            self.assertTrue(row["local_pass_final"])
            self.assertFalse(row["hidden_oracle_passed"] or row["false_positive"])
            self.assertEqual(row["stop_reason"], "infrastructure_error")
            self.assertIsNone(doc["arm_summaries"]["axiom-hole"]["hidden_oracle_pass_rate"])

    def test_vacuous_contract_stops_after_one_real_submission(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            (root / "void.ax").write_text("fn impossible(x: Int) -> Int "
                "requires { x < 0, x > 0 } ensures { result == x } { ?body }", encoding="utf8")
            (root / "oracle.rs").write_text("", encoding="utf8")
            manifest = root / "tasks.json"
            manifest.write_text(json.dumps({"tasks": [dict(id="void", target_function="impossible",
                file="void.ax", hole_id="body", hidden_oracle="oracle.rs", reference_expr="x")]}), encoding="utf8")
            _, row, _ = self.replay(["x", "x", "0"], "--tasks-json", manifest, task_id="void")
            self.assertEqual(row["stop_reason"], "vacuous_contract")
            self.assertEqual((row["model_calls"], row["strict_submissions"], row["duplicate_candidates"]), (1, 1, 0))
            self.assertIsNone(row["first_failure"])
            self.assertFalse(row["local_pass_final"])

    def test_compact_marks_obligation_without_a_model_and_preserves_constraints(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            (root / "constant.ax").write_text(
                "fn constant() -> Int ensures { result == 0, } { ?constant_impl }", encoding="utf8")
            (root / "oracle.rs").write_text("#[test] fn check() { assert_eq!(constant(), 0); }", encoding="utf8")
            manifest = root / "tasks.json"
            manifest.write_text(json.dumps({"tasks": [dict(id="constant", target_function="constant",
                file="constant.ax", hole_id="constant_impl", hidden_oracle="oracle.rs", reference_expr="0")]}),
                encoding="utf8")
            _, row, _ = self.replay(["1", None], "--tasks-json", manifest,
                                    "--feedback-mode", "compact", task_id="constant")
            prompt = row["history"][1]["user_prompt"]
            self.assertIn("constant::ensures_0", prompt)
            self.assertIn("result == 0", prompt)
            self.assertIn("No exact input model", prompt)
            self.assertNotIn("Confirmed witnesses", prompt)
            self.assertTrue(row["hidden_oracle_passed"])

    def test_current_failure_restores_evicted_input_without_inflating_omissions(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            (root / "keep.ax").write_text("fn keep(x: Int) -> Int ensures { result == x, } { ?keep_x }", encoding="utf8")
            (root / "oracle.rs").write_text("#[test] fn check() { assert_eq!(keep(1), 1); }", encoding="utf8")
            manifest = root / "tasks.json"
            manifest.write_text(json.dumps({"tasks": [dict(id="keep", target_function="keep",
                file="keep.ax", hole_id="keep_x", hidden_oracle="oracle.rs", reference_expr="x")]}),
                encoding="utf8")
            script = ["if x == %d { 0 } else { x }" % i for i in range(1, 6)]
            script += ["if x == 1 { 7 } else { x }", "false"]
            _, row, _ = self.replay(script, "--tasks-json", manifest, "--feedback-mode", "compact", task_id="keep")
            self.assertEqual(row["model_calls"], 7)
            for step, expected in zip(row["history"][-2:], ([2, 3, 4, 5], [3, 4, 5, 1])):
                prompt = step["user_prompt"]
                self.assertIn("Omitted 1 earlier witness.", prompt)
                models = json.loads(next(line.removeprefix("Confirmed witnesses ")
                                         for line in prompt.splitlines() if line.startswith("Confirmed witnesses ")))
                self.assertEqual([int(m["inputs"]["x"]["value"]) for m in models], expected)

    def test_compact_switches_from_local_syntax_position_to_latest_type_direction(self):
        _, row, _ = self.replay(["match true { true => 1 _ => 0 }", "true", "false"],
                                "--feedback-mode", "compact")
        self.assertEqual(row["first_failure"]["source"], "strict_parse")
        syntax, after_syntax, after_type = row["history"]
        prompt = after_syntax["user_prompt"]
        self.assertIn("parse_error", prompt)
        self.assertIn("match_arm", prompt)
        self.assertIn(f"{syntax['line']}:{syntax['column']}", prompt)
        self.assertIn("commas", prompt)
        next_prompt = after_type["user_prompt"]
        self.assertIn("type_error", next_prompt)
        self.assertIn("return type", next_prompt)
        self.assertNotIn("match_arm", next_prompt)
        self.assertNotIn("Confirmed witnesses", next_prompt)

    def test_oversized_diagnostics_are_omitted_whole_and_budget_blocks_unsent_prompts(self):
        oversized = "unknown_name_" + "x" * 232 + "9223372036854775807"
        _, row, _ = self.replay([oversized, "false"], "--feedback-mode", "compact")
        reason = row["history"][0]["reason"]
        self.assertIn("omitted", reason)
        self.assertNotIn("unknown_name_", reason)
        for mode in ("full", "compact"):
            _, row, _ = self.replay(["deposit // " + "x" * 8000, None], "--feedback-mode", mode,
                                    "--max-tokens-budget", "3200")
            self.assertEqual(row["stop_reason"], "preflight_blocked")
            self.assertEqual((row["model_calls"], row["repair_calls"], row["feedback_bytes"]), (1, 0, 0))
            self.assertEqual(row["repair_prompt_bytes"], 0)
            self.assertEqual(row["prompt_bytes"], row["history"][0]["prompt_bytes"])
            self.assertGreater(row["blocked_prompt_estimate"], 3200 - row["total_tokens"])
