#!/usr/bin/env python3
"""Unit tests for budget enforcement, ablation controls, and failure classification in run_eval.py."""

from __future__ import annotations

import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

EVAL_DIR = Path(__file__).resolve().parent
if str(EVAL_DIR) not in sys.path:
    sys.path.insert(0, str(EVAL_DIR))

import run_eval  # noqa: E402


class TestRunEvalBudgetAndAblation(unittest.TestCase):
    def test_hard_preflight_blocks_overshoot_and_clamps_completion_tokens(self) -> None:
        sys_p = "x" * 400  # 100 est tokens
        usr_p = "y" * 800  # 200 est tokens

        # Used 29800 of 30000 -> remaining 200 <= est_prompt 300 -> block before sending
        allowed, clamp = run_eval.compute_request_budget(30000, 29800, "hard-preflight", sys_p, usr_p)
        self.assertFalse(allowed)
        self.assertIsNone(clamp)

        # Used 20000 of 30000 -> remaining 10000 > est_prompt 300 -> clamp to 9700
        allowed, clamp = run_eval.compute_request_budget(30000, 20000, "hard-preflight", sys_p, usr_p)
        self.assertTrue(allowed)
        self.assertEqual(clamp, 9700)

        # Unlimited budget -> allow without clamp
        allowed, clamp = run_eval.compute_request_budget(None, 99999, "hard-preflight", sys_p, usr_p)
        self.assertTrue(allowed)
        self.assertIsNone(clamp)

    def test_soft_between_steps_allows_inflight_overshoot_until_post_step(self) -> None:
        sys_p = "x" * 4000
        usr_p = "y" * 4000

        # Used 29800 < 30000 -> legacy soft mode still sends request with no clamp
        allowed, clamp = run_eval.compute_request_budget(30000, 29800, "soft-between-steps", sys_p, usr_p)
        self.assertTrue(allowed)
        self.assertIsNone(clamp)

        # Used 30000 >= 30000 -> stops between steps
        allowed, clamp = run_eval.compute_request_budget(30000, 30000, "soft-between-steps", sys_p, usr_p)
        self.assertFalse(allowed)
        self.assertIsNone(clamp)

    def test_ablation_disable_v3_context_strips_doc_and_restores_helpers(self) -> None:
        axiom_bin = run_eval.find_axiom_bin(None)
        t01_dir = EVAL_DIR / "tasks" / "t01_ns_settlement"
        entry = t01_dir / "settlement_main.ax"
        rc, out, err, _ = run_eval.run_cmd([str(axiom_bin), "extract-holes", str(entry)])
        self.assertEqual(rc, 0, err or out)
        tasks = run_eval.parse_json_stdout(out)
        self.assertIsInstance(tasks, list)
        self.assertTrue(tasks)
        ht = tasks[0]
        v3_helpers = len(ht.get("available_helpers") or [])

        ablated = run_eval.apply_v3_context_ablation(ht, sorted(t01_dir.glob("*.ax")))
        self.assertNotIn("doc_comment", ablated)
        self.assertGreater(
            len(ablated.get("available_helpers") or []),
            v3_helpers,
            "disabling v3 context should restore unpruned helper signatures",
        )

    def test_ablation_mul_div_floor_and_repair_hint_flags(self) -> None:
        with_hint = run_eval.build_axiom_system_prompt(True)
        without_hint = run_eval.build_axiom_system_prompt(False)
        self.assertIn("mul_div_floor", with_hint)
        self.assertNotIn("mul_div_floor", without_hint)

        sub_dto = {
            "status": "REJECTED",
            "reason": "parse error",
            "repair_hint": "Use `if cond { a } else { b }`.",
        }
        fb_on = run_eval.format_axiom_submit_feedback(sub_dto, include_repair_hint=True)
        fb_off = run_eval.format_axiom_submit_feedback(sub_dto, include_repair_hint=False)
        self.assertIn("Repair Hint:", fb_on)
        self.assertNotIn("Repair Hint:", fb_off)

    def test_committed_gpt4o_mini_upgraded_failure_breakdown(self) -> None:
        data = json.loads(
            (EVAL_DIR / "results_ab_gpt_4o_mini_chatanywhere_upgraded.json").read_text(encoding="utf-8")
        )
        rba = data["results_by_arm"]

        t01_mono = next(r for r in rba["rust-monolith"] if r["id"] == "t01_ns_settlement")
        self.assertEqual(t01_mono["total_tokens"], 41655)
        self.assertGreater(t01_mono["total_tokens"], data["max_tokens_budget"])

        axiom_rows = {r["id"]: r for r in rba["axiom-hole"]}
        t03_kinds = [run_eval.classify_axiom_step_failure(h) for h in axiom_rows["t03_safe_capped_credit"]["history"]]
        t06_kinds = [run_eval.classify_axiom_step_failure(h) for h in axiom_rows["t06_escrow_matrix"]["history"]]
        t07_kinds = [run_eval.classify_axiom_step_failure(h) for h in axiom_rows["t07_effect_sandbox"]["history"]]

        # These older reports record rejection but lack the solver diagnosis.
        self.assertEqual(t03_kinds, ["axiom_rejected", "type_error", "axiom_rejected"])
        self.assertEqual(t06_kinds, ["parse_error", "parse_error", "parse_error"])
        self.assertEqual(
            [h["completion_tokens"] for h in axiom_rows["t06_escrow_matrix"]["history"]],
            [646, 646, 646],
        )
        self.assertEqual(t07_kinds, ["parse_error", "type_error", "axiom_rejected"])

    def test_find_rustc_bin_preserves_symlink_basename(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            target = root / "rustup"
            target.write_text("#!/bin/sh\n", encoding="utf-8")
            link = root / "rustc"
            try:
                os.symlink(target, link)
            except (OSError, NotImplementedError):
                # Windows without symlink privileges: assert Path.resolve is never called.
                with (
                    mock.patch.object(run_eval.shutil, "which", return_value=str(target)),
                    mock.patch.object(Path, "resolve", side_effect=AssertionError("must not call resolve()")),
                ):
                    got = run_eval.find_rustc_bin(None)
                self.assertEqual(got, Path(os.path.abspath(str(target))))
                with mock.patch.object(Path, "resolve", side_effect=AssertionError("must not call resolve()")):
                    got_exp = run_eval.find_rustc_bin(str(target))
                self.assertEqual(got_exp, Path(os.path.abspath(str(target))))
                return

            with mock.patch.object(run_eval.shutil, "which", return_value=str(link)):
                got = run_eval.find_rustc_bin(None)
            self.assertEqual(got.name, "rustc")
            self.assertEqual(got, Path(os.path.abspath(str(link))))
            got_exp = run_eval.find_rustc_bin(str(link))
            self.assertEqual(got_exp.name, "rustc")
            self.assertEqual(got_exp, Path(os.path.abspath(str(link))))

    def test_budget_classification_and_provider_refusals_through_the_runner(self):
        # No external traffic. Both arms see the same provider response.
        task = next(x for x in run_eval.load_manifest(EVAL_DIR / "tasks.json")[1]
                    if x["id"].startswith("t03_"))
        binary = run_eval.find_axiom_bin(None)
        for usage, message, category, budget in [
            ({"total_tokens": 20001}, {"content": "candidate"}, "token_budget_exceeded", "over_budget"),
            ({}, {"content": "candidate"}, "usage_unavailable", "unknown_usage"),
            ({"total_tokens": 123}, {"refusal": "private reason"}, "provider_refusal", "within_budget"),
            ({"total_tokens": 150}, {}, "empty_response", "within_budget"),
        ]:
            for arm in ["axiom-hole", "rust-micro"]:
                with self.subTest(arm=arm, category=category), tempfile.TemporaryDirectory() as td:
                    out = Path(td) / "report.json"
                    args = run_eval.build_parser().parse_args([
                        "--mode", "ab", "--engine", "ollama", "--max-steps", "3",
                        "--arms", arm, "--max-tokens-budget", "20000", "--out-json", str(out),
                        "--out-md", str(out.with_suffix(".md")),
                    ])
                    reply = {"usage": usage, "choices": [{"message": message}]}
                    with mock.patch.object(run_eval, "http_post_json", return_value=reply) as post, \
                            mock.patch("builtins.print"):
                        run_eval.run_ab_mode(binary, Path("unused"), EVAL_DIR / "tasks.json", [task], args)
                    report = json.loads(out.read_text("utf8"))
                    row = report["results_by_arm"][arm][0]
                    self.assertEqual(post.call_count, 1)
                    self.assertFalse(row["hidden_oracle_passed"])
                    self.assertEqual(row["result_class"], category)
                    self.assertEqual(row["budget_status"], budget)
                    self.assertEqual(row["total_tokens"], usage.get("total_tokens"))
                    self.assertGreater(row["history"][0]["estimated_prompt_tokens"], 0)
                    self.assertNotIn("private reason", json.dumps(report))
                    self.assertIn(category, out.with_suffix(".md").read_text("utf8"))

    def test_unreliable_provider_totals_do_not_grant_extra_budget(self):
        for total in (-1, True, 4):
            reply = {"choices": [{"message": {"content": "ok"}}],
                     "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": total}}
            with mock.patch.object(run_eval, "http_post_json", return_value=reply):
                result = run_eval.call_llm_api(engine="openai-compat", model="m", base_url="https://example.invalid",
                    api_key="dummy", proxy=None, temperature=0, timeout_secs=10,
                    system_prompt="s", user_prompt="u", secrets=[], max_completion_tokens=25)
            self.assertFalse(result["usage_reported"])
            self.assertGreaterEqual(result["total_tokens"], 15)

    def test_submission_failure_stops_calls_and_keeps_unpriced_usage(self):
        task = next(t for t in run_eval.load_manifest(EVAL_DIR / "tasks.json")[1]
                    if t["id"].startswith("t03_"))
        binary = run_eval.find_axiom_bin(None)
        actual_run = run_eval.run_cmd
        for rc, output, category in [(-1, "", "cli_timeout"), (1, "", "cli_error"),
                                     (0, "{}", "cli_error")]:
            def run(cmd, **kwargs):
                if cmd[1:3] == ["pool", "submit"]:
                    return rc, output, "", 2000
                return actual_run(cmd, **kwargs)

            with self.subTest(category=category, output=output), tempfile.TemporaryDirectory() as td:
                out = Path(td) / "report.json"
                args = run_eval.build_parser().parse_args([
                    "--mode", "ab", "--engine", "ollama", "--max-steps", "3",
                    "--arms", "axiom-hole", "--out-json", str(out),
                    "--out-md", str(out.with_suffix(".md")),
                ])
                args.price_input_per_1m = args.price_output_per_1m = 1.0
                reply = {"choices": [{"message": {"content": "balance"}}],
                         "usage": {"prompt_tokens": 2, "completion_tokens": 1, "total_tokens": 30}}
                with mock.patch.object(run_eval, "run_cmd", side_effect=run), \
                        mock.patch.object(run_eval, "http_post_json", return_value=reply) as post, \
                        mock.patch("builtins.print"):
                    run_eval.run_ab_mode(binary, Path("unused"), EVAL_DIR / "tasks.json", [task], args)
                doc = json.loads(out.read_text("utf8"))
                row = doc["results_by_arm"]["axiom-hole"][0]
                self.assertEqual(post.call_count, 1)
                self.assertEqual(row["result_class"], category)
                self.assertEqual(row["history"][0]["failure_kind"], category)
                self.assertEqual(row["total_tokens"], 30)
                self.assertIsNone(doc["arm_summaries"]["axiom-hole"]["estimated_cost_usd"])

    def test_lost_provider_response_is_not_retried_outside_call_budget(self):
        opener = mock.Mock()
        opener.open.side_effect = run_eval.urllib.error.URLError("response lost")
        with mock.patch.object(run_eval.time, "sleep"), self.assertRaises(RuntimeError):
            run_eval.http_post_json(opener, "https://example.invalid", {}, {}, 10, [])
        self.assertEqual(opener.open.call_count, 1)

    def test_call_llm_api_clamps_provider_max_completion_tokens(self) -> None:
        captured: list[dict] = []

        def fake_post(_opener, _url, _headers, payload, _timeout, _secrets):
            captured.append(payload)
            return {
                "choices": [{"message": {"content": "ok"}}],
                "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15},
                "candidates": [{"content": {"parts": [{"text": "ok"}]}}],
                "usageMetadata": {"promptTokenCount": 10, "candidatesTokenCount": 5, "totalTokenCount": 15},
            }

        with mock.patch.object(run_eval, "http_post_json", side_effect=fake_post):
            run_eval.call_llm_api(
                engine="openai-compat",
                model="gpt-4o-mini",
                base_url="https://example.invalid/v1/chat/completions",
                api_key="dummy",
                proxy=None,
                temperature=0.0,
                timeout_secs=10,
                system_prompt="sys",
                user_prompt="usr",
                secrets=[],
                max_completion_tokens=29119,
            )
            run_eval.call_llm_api(
                engine="gemini",
                model="gemini-2.5-flash",
                base_url="https://example.invalid/v1beta",
                api_key="dummy",
                proxy=None,
                temperature=0.0,
                timeout_secs=10,
                system_prompt="sys",
                user_prompt="usr",
                secrets=[],
                max_completion_tokens=20000,
            )

        self.assertEqual(captured[0]["max_tokens"], 16384)
        self.assertEqual(captured[1]["generationConfig"]["maxOutputTokens"], 8192)


if __name__ == "__main__":
    unittest.main(verbosity=2)
