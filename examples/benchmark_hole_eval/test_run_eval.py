#!/usr/bin/env python3
"""Unit tests for budget enforcement, ablation controls, and failure classification in run_eval.py."""

from __future__ import annotations

import hashlib
import io
import json
import os
import shutil
import subprocess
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
    def test_host_success_requires_a_complete_nonempty_rust_test_run(self):
        for report in ("", "running 1 test", "test result: ok. 1 passed; 0 failed;",
                       "test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;",
                       "test result: ok. 1 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out;"):
            with self.subTest(report=report), mock.patch.object(
                    run_eval, "run_cmd", return_value=(0, report, "", 1)):
                result = run_eval.compile_and_run_rust_tests(Path("rustc"), "", "")
                self.assertFalse(result["passed"])

    def test_incomplete_responses_never_supply_candidates_even_with_parseable_text(self):
        choice = {"message": {"content": "1"}}
        for engine, reply in [
            ("openai", {"choices": [dict(choice, finish_reason="tool_calls")]}),
            ("openai-compat", {"choices": [dict(choice, finish_reason=None)]}),
            ("ollama", {"choices": [choice], "error": {"message": "incomplete"}}),
            ("ollama", {"choices": [{"message": {"content": 1}}]}),
            ("anthropic", {"content": [{"type": "text", "text": "1"}], "stop_reason": "tool_use"}),
            ("gemini", {"candidates": [{"content": {"parts": [{"text": "1"}]}, "finishReason": "OTHER"}]}),
        ]:
            with self.subTest(engine=engine, reply=reply), mock.patch.object(
                    run_eval, "http_post_json", return_value=reply):
                response = run_eval.call_llm_api(engine=engine, model="m", base_url="https://example.invalid",
                    api_key=None, proxy=None, temperature=0, timeout_secs=10, system_prompt="s",
                    user_prompt="u", secrets=[])
                self.assertTrue(response["incomplete_response"])
                self.assertEqual(response["text"], "")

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

    def test_truncated_provider_reply_cannot_be_submitted_as_an_expression(self):
        with tempfile.TemporaryDirectory() as td:
            out = Path(td) / "report.json"
            payload = {"choices": [{"finish_reason": "length", "message": {"content": "balance"}}],
                       "usage": {"prompt_tokens": 240, "completion_tokens": 1, "total_tokens": 241}}
            binary = run_eval.find_axiom_bin(os.getenv("AXIOM_BIN"))
            with mock.patch.object(run_eval, "http_post_json", return_value=payload) as post:
                run_eval.main(["--mode", "ab", "--arms", "axiom-hole", "--task", "t03_safe_capped_credit",
                               "--engine", "ollama", "--out-json", str(out), "--axiom-bin", str(binary)])
            row, = json.loads(out.read_text("utf8"))["results_by_arm"]["axiom-hole"]
            self.assertEqual((post.call_count, row["strict_submissions"], row["total_tokens"]), (1, 0, 241))
            self.assertEqual(row["stop_reason"], "infrastructure_error")
            self.assertEqual(row["failure_category"], "incomplete_response")

    @unittest.skipUnless(os.getenv("AXIOM_BIN"), "set AXIOM_BIN to the built CLI")
    def test_changed_workspace_prevents_request_with_stale_witnesses(self):
        with tempfile.TemporaryDirectory() as td:
            out = Path(td) / "report.json"
            actual_run = run_eval.run_cmd

            def run(cmd, **kwargs):
                result = actual_run(cmd, **kwargs)
                if cmd[1:3] == ["pool", "submit"]:
                    entry = Path(cmd[3]).resolve()
                    self.assertTrue(entry.is_relative_to(Path(tempfile.gettempdir()).resolve()))
                    self.assertTrue(entry.parent.name.startswith("axiom-ab-"))
                    with entry.open("a", encoding="utf8") as stream:
                        stream.write("\n// workspace changed after verification\n")
                return result

            response = {"choices": [{"message": {"content": "deposit"}}], "usage": {"total_tokens": 80}}
            with mock.patch.object(run_eval, "run_cmd", side_effect=run), \
                    mock.patch.object(run_eval, "http_post_json", return_value=response) as post:
                run_eval.main(["--mode", "ab", "--arms", "axiom-hole", "--task", "t03_safe_capped_credit",
                               "--engine", "ollama", "--out-json", str(out), "--axiom-bin", os.environ["AXIOM_BIN"]])
            row, = json.loads(out.read_text("utf8"))["results_by_arm"]["axiom-hole"]
            self.assertEqual((post.call_count, row["strict_submissions"], row["total_tokens"]), (1, 1, 80))
            self.assertEqual(row["history"][0]["failure_kind"], "smt_counterexample")
            self.assertEqual((row["stop_reason"], row["failure_category"]), ("infrastructure_error", "context_changed"))

    @unittest.skipUnless(os.getenv("AXIOM_BIN"), "set AXIOM_BIN to the built CLI")
    def test_compat_servers_are_matched_by_resolved_endpoint_without_disclosing_urls(self):
        with tempfile.TemporaryDirectory() as td:
            reports, fingerprints = [], []
            for server, flags in (("east", []), ("west", ["--disable-mul-div-floor-hint"]),
                                  ("east", ["--forbid-mul-div-floor"])):
                url = f"https://{server}.example.invalid/private-service-key/v1"
                out = Path(td) / f"run{len(reports)}.json"
                reports.append(out)
                response = {"choices": [{"message": {"content": "true"}}], "usage": {"total_tokens": 50}}
                if len(reports) == 3:
                    flags.extend(["--base-url", url + "/chat/completions"])
                with mock.patch.dict(os.environ, {"AXIOM_LLM_BASE_URL": url, "AXIOM_LLM_API_KEY": "mock-api-key"}), \
                        mock.patch.object(run_eval, "http_post_json", return_value=response) as post:
                    run_eval.main(["--mode", "ab", "--arms", "axiom-hole", "--task", "t03_safe_capped_credit",
                                   "--engine", "openai-compat", "--round-id", "one", "--max-steps", "1",
                                   "--out-json", str(out), "--axiom-bin", os.environ["AXIOM_BIN"], *flags])
                self.assertEqual(post.call_args.args[1], url + "/chat/completions")
                report = out.read_text("utf8")
                self.assertNotIn("example.invalid", report)
                self.assertNotIn("private-service-key", report)
                self.assertNotIn("mock-api-key", report)
                fingerprints.append(json.loads(report)["endpoint_digest"])
            self.assertNotEqual(fingerprints[0], fingerprints[1])
            self.assertEqual(fingerprints[0], fingerprints[2])
            summary = Path(td) / "summary.json"
            subprocess.run([sys.executable, EVAL_DIR / "summarize_runs.py", *reports,
                            "--out-json", summary, "--out-md", summary.with_suffix(".md")], check=True)
            result = json.loads(summary.read_text("utf8"))
            self.assertEqual(len(result["ablation"]["groups"]), 2)
            for panel in result["ablation"]["groups"]:
                self.assertEqual(panel["comparisons"]["hint_when_allowed"]["paired"], 0)

    @unittest.skipUnless(os.getenv("AXIOM_BIN"), "set AXIOM_BIN to the built CLI")
    def test_toolchain_drift_stops_before_submission_and_preserves_charged_call(self):
        with tempfile.TemporaryDirectory() as td:
            out = Path(td) / "report.json"
            binary = Path(os.environ["AXIOM_BIN"]).resolve()
            status, stdout, _, _ = run_eval.run_cmd([str(binary), "solver-info", "--json"])
            self.assertEqual(status, 0)
            info = json.loads(stdout)
            # The CLI has just been executed and can still be locked by Windows.
            # Use a disposable solver copy that has never been started instead.
            solver = Path(shutil.copy2(info["path"], td))
            lock = Path(td) / "tools.json"
            lock.write_text(json.dumps(dict(
                axiom=dict(path=str(binary), sha256=hashlib.sha256(binary.read_bytes()).hexdigest()),
                solver=dict(path=str(solver), sha256=info["sha256"]))), encoding="utf8")

            def response(*_):
                with solver.open("ab") as stream:
                    stream.write(b"drift")
                return {"choices": [{"message": {"content": "balance"}}], "usage": {"total_tokens": 130}}

            with mock.patch.object(run_eval, "http_post_json", side_effect=response) as post:
                rc = run_eval.main(["--mode", "ab", "--arms", "axiom-hole", "--task", "t03_safe_capped_credit",
                                    "--engine", "ollama", "--round-id", "one", "--out-json", str(out),
                                    "--toolchain-lock", str(lock)])
            row, = json.loads(out.read_text("utf8"))["results_by_arm"]["axiom-hole"]
            self.assertEqual((post.call_count, row["strict_submissions"], row["total_tokens"]), (1, 0, 130))
            self.assertEqual((row["stop_reason"], row["failure_category"]), ("infrastructure_error", "toolchain_drift"))
            self.assertTrue(row["interrupted"])
            self.assertNotEqual(rc, 0)

    def test_submission_failure_stops_calls_and_keeps_unpriced_usage(self):
        task = next(t for t in run_eval.load_manifest(EVAL_DIR / "tasks.json")[1]
                    if t["id"].startswith("t03_"))
        binary = run_eval.find_axiom_bin(os.getenv("AXIOM_BIN"))
        actual_run = run_eval.run_cmd
        def dto(status, **fields):
            return json.dumps(dict(hole="t03_capped_credit_impl", status=status,
                                   proved=status == "ACCEPTED", **fields))

        def accepted(**changes):
            fields = dict(solver="Z3", solver_version="5.5.0", obligations_checked=1, cas_events=[],
                          upgraded_to_verified=False, counter_example=None, reason=None, conflict_report=None)
            return dto("ACCEPTED", **{**fields, **changes})

        for rc, output, category in [(-1, "", "cli_timeout"), (1, "", "cli_error"),
                                     (0, "{}", "cli_error"), (0, dto("ACCEPTED"), "cli_error"),
                                     (0, accepted(failed_obligations=[{"id": "safe_capped_credit::ensures_1"}]), "cli_error"),
                                     (0, accepted(counter_example="deposit = 1 (Int)"), "cli_error"),
                                     (0, accepted(error_kind="type_error"), "cli_error"),
                                     (0, accepted(obligations_checked=0), "cli_error"),
                                     (0, accepted(cas_events=[{"CascadeVerificationFailed": {}}]), "cli_error"),
                                     (0, accepted().replace('"proved": true', '"proved": false, "proved": true'), "cli_error"),
                                     (1, dto("REJECTED", reason="SMT counterexample found violating contract",
                                             counter_example="balance = 0 (Int)", cas_events=[], solver=None,
                                             solver_version=None, obligations_checked=None, conflict_report=None,
                                             upgraded_to_verified=False), "cli_error"),
                                     (1, dto("REJECTED", error_kind="cli_error", reason="tool error"), "cli_error"),
                                     (1, dto("REJECTED", error_kind="future", reason="unknown"), "cli_error"),
                                     (1, dto("REJECTED", error_kind="type_error", solver="Z3", reason="type"), "cli_error"),
                                     (1, dto("REJECTED"), "cli_error"), (1, dto("UNKNOWN"), "solver_unknown"),
                                     (1, dto("SKIPPED"), "solver_skipped"), (None, "", "cancelled")]:
            def run(cmd, **kwargs):
                if cmd[1:3] == ["pool", "submit"]:
                    if rc is None:
                        raise KeyboardInterrupt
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
                self.assertEqual(row["stop_reason"], "infrastructure_error")
                self.assertFalse(row["local_pass_final"])
                self.assertEqual((row["strict_submissions"], row["duplicate_candidates"]), (1, 0))
                self.assertEqual(row["history"][0]["failure_kind"], category)
                self.assertEqual(row["total_tokens"], 30)
                self.assertIsNone(doc["arm_summaries"]["axiom-hole"]["estimated_cost_usd"])

    def test_http_error_preserves_measured_usage_without_submitting_or_scoring_text(self):
        task = next(t for t in run_eval.load_manifest(EVAL_DIR / "tasks.json")[1]
                    if t["id"].startswith("t03_"))
        binary = run_eval.find_axiom_bin(os.getenv("AXIOM_BIN"))
        body = {"usage": {"prompt_tokens": 9, "completion_tokens": 4, "total_tokens": 13},
                "choices": [{"message": {"content": "balance"}}], "private": "do-not-log"}
        opener = mock.Mock()
        opener.open.side_effect = run_eval.urllib.error.HTTPError(
            "https://example.invalid", 503, "do-not-log", {}, io.BytesIO(json.dumps(body).encode()))
        with tempfile.TemporaryDirectory() as td:
            out = Path(td) / "run.json"
            args = run_eval.build_parser().parse_args([
                "--mode", "ab", "--engine", "ollama", "--max-steps", "2",
                "--arms", "axiom-hole", "--out-json", str(out), "--out-md", str(out.with_suffix(".md"))])
            with mock.patch.object(run_eval, "build_http_opener", return_value=opener), mock.patch("builtins.print"):
                run_eval.run_ab_mode(binary, Path("unused"), EVAL_DIR / "tasks.json", [task], args)
            doc = json.loads(out.read_text("utf8"))
            row, = doc["results_by_arm"]["axiom-hole"]
            self.assertEqual((opener.open.call_count, row["strict_submissions"]), (1, 0))
            self.assertEqual((row["failure_category"], row["token_source"], row["total_tokens"]),
                             ("api_error", "provider", 13))
            summary = doc["arm_summaries"]["axiom-hole"]
            self.assertEqual((summary["interrupted_tasks"], summary["total_tokens"]), (1, 13))
            self.assertIsNone(summary["hidden_oracle_pass_rate"])
            markdown = out.with_suffix(".md").read_text("utf8")
            self.assertIn("unknown", markdown)
            self.assertNotIn("do-not-log", json.dumps(doc) + markdown)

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
