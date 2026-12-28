#!/usr/bin/env python3
"""Unit and integration tests for examples/benchmark_ab_v13/run_ab.py."""

from __future__ import annotations

import http.server
import json
import os
import sys
import tempfile
import threading
import unittest
from pathlib import Path
from typing import Any

PACK_DIR = Path(__file__).resolve().parent
if str(PACK_DIR) not in sys.path:
    sys.path.insert(0, str(PACK_DIR))

import run_ab  # noqa: E402
from validate_pack import locate_axiom_bin  # noqa: E402


class _MockHTTPHandler(http.server.BaseHTTPRequestHandler):
    routes: dict[str, tuple[int, dict[str, Any]]] = {}
    captured_requests: list[dict[str, Any]] = []

    def do_POST(self) -> None:  # noqa: N802
        length = int(self.headers.get("Content-Length", "0"))
        body = self.rfile.read(length).decode("utf-8", errors="replace")
        self.captured_requests.append({
            "path": self.path,
            "headers": {k.lower(): v for k, v in self.headers.items()},
            "body": json.loads(body) if body else {},
        })
        status, resp_obj = self.routes.get(self.path, (404, {"error": "not found"}))
        raw = json.dumps(resp_obj).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def log_message(self, format: str, *args: Any) -> None:  # noqa: A002
        pass


class _LocalTestServer:
    def __init__(self, routes: dict[str, tuple[int, dict[str, Any]]]) -> None:
        self.handler = type("BoundHandler", (_MockHTTPHandler,), {
            "routes": routes,
            "captured_requests": [],
        })
        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), self.handler)
        self.port = self.server.server_address[1]
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)

    @property
    def base_url(self) -> str:
        return f"http://127.0.0.1:{self.port}"

    def __enter__(self) -> "_LocalTestServer":
        self.thread.start()
        return self

    def __exit__(self, *exc: Any) -> None:
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(timeout=5)


def _load_task(task_id: str) -> dict[str, Any]:
    manifest = json.loads((PACK_DIR / "tasks.json").read_text(encoding="utf-8"))
    for task in manifest["tasks"]:
        if task["id"] == task_id:
            return task
    raise KeyError(task_id)


class ProviderParsingAndTransportTests(unittest.TestCase):
    def test_gemini_usage_parsing_and_header_auth(self) -> None:
        secret = "gem-secret-token-xyz-999"
        path = "/v1beta/models/gemini-2.5-flash:generateContent"
        routes = {
            path: (
                200,
                {
                    "candidates": [
                        {"content": {"parts": [{"text": "42"}]}}
                    ],
                    "usageMetadata": {
                        "promptTokenCount": 120,
                        "candidatesTokenCount": 35,
                        "totalTokenCount": 155,
                    },
                },
            )
        }
        with _LocalTestServer(routes) as srv:
            cfg = run_ab.EvalConfig(
                provider="gemini",
                model="gemini-2.5-flash",
                base_url=srv.base_url,
                temperature=0.0,
            )
            client = run_ab.ProviderClient(cfg, api_key=secret)
            resp = client.complete("sys", "usr")
            self.assertEqual(resp.text, "42")
            self.assertEqual(resp.usage.prompt_tokens, 120)
            self.assertEqual(resp.usage.completion_tokens, 35)
            self.assertEqual(resp.usage.total_tokens, 155)

            req = srv.handler.captured_requests[0]
            self.assertEqual(req["path"], path)
            self.assertNotIn(secret, req["path"])
            self.assertEqual(req["headers"].get("x-goog-api-key"), secret)
            self.assertEqual(req["body"]["generationConfig"]["temperature"], 0.0)

    def test_gemini_http_error_redacts_secret(self) -> None:
        secret = "gem-redact-me-123"
        path = "/v1beta/models/gemini-2.5-flash:generateContent"
        routes = {
            path: (401, {"error": {"message": f"bad key {secret}"}})
        }
        with _LocalTestServer(routes) as srv:
            cfg = run_ab.EvalConfig(
                provider="gemini",
                model="gemini-2.5-flash",
                base_url=srv.base_url,
            )
            client = run_ab.ProviderClient(cfg, api_key=secret)
            with self.assertRaises(run_ab.HarnessError) as ctx:
                client.complete("sys", "usr")
            self.assertNotIn(secret, str(ctx.exception))
            self.assertIn("[REDACTED]", str(ctx.exception))

    def test_openai_compat_usage_parsing_and_bearer_auth(self) -> None:
        secret = "sk-compat-secret-abc-777"
        path = "/v1/chat/completions"
        routes = {
            path: (
                200,
                {
                    "choices": [
                        {"message": {"role": "assistant", "content": "SettlementDecision.EmptyBatch"}}
                    ],
                    "usage": {
                        "prompt_tokens": 210,
                        "completion_tokens": 45,
                        "total_tokens": 255,
                    },
                },
            )
        }
        with _LocalTestServer(routes) as srv:
            cfg = run_ab.EvalConfig(
                provider="openai-compat",
                model="local-coder",
                base_url=srv.base_url,
                temperature=0.0,
            )
            client = run_ab.ProviderClient(cfg, api_key=secret)
            resp = client.complete("sys", "usr")
            self.assertEqual(resp.text, "SettlementDecision.EmptyBatch")
            self.assertEqual(resp.usage.prompt_tokens, 210)
            self.assertEqual(resp.usage.completion_tokens, 45)
            self.assertEqual(resp.usage.total_tokens, 255)

            req = srv.handler.captured_requests[0]
            self.assertEqual(req["headers"].get("authorization"), f"Bearer {secret}")
            self.assertEqual(req["body"]["temperature"], 0.0)
            self.assertEqual(req["body"]["model"], "local-coder")

    def test_missing_usage_fails_closed(self) -> None:
        with self.assertRaises(run_ab.HarnessError):
            run_ab.parse_gemini_response({"candidates": [{"content": {"parts": [{"text": "ok"}]}}]})
        with self.assertRaises(run_ab.HarnessError):
            run_ab.parse_openai_response({"choices": [{"message": {"content": "ok"}}]})

    def test_cost_estimate_and_unset_na(self) -> None:
        self.assertIsNone(run_ab.estimate_cost_usd(1000, 500, None, None))
        self.assertAlmostEqual(
            run_ab.estimate_cost_usd(1_000_000, 500_000, 1.5, 6.0) or 0.0,
            4.5,
            places=6,
        )


class PolicyAndBudgetTests(unittest.TestCase):
    def test_refuses_non_real_runs_without_dry_run_flag(self) -> None:
        self.assertEqual(run_ab.main([]), 2)
        self.assertEqual(run_ab.main(["--provider", "mock", "--model", "fake"]), 2)
        self.assertEqual(run_ab.main(["--provider", "fake-llm", "--model", "x"]), 2)

    def test_hard_token_budget_stops_before_extra_llm_call(self) -> None:
        task = _load_task("01_batch_settlement")
        axiom_bin = locate_axiom_bin(None)
        cfg = run_ab.EvalConfig(
            provider="openai-compat",
            model="test-model",
            temperature=0.0,
            max_steps=5,
            max_total_tokens=1000,
        )
        rust_calls = 0
        axiom_calls = 0

        def failing_completer(arm: str, _sys: str, _usr: str, step: int) -> run_ab.LLMResponse:
            nonlocal rust_calls, axiom_calls
            if arm == "rust":
                rust_calls += 1
                return run_ab.LLMResponse(
                    text="fn broken( { ",
                    usage=run_ab.LLMUsage(prompt_tokens=400, completion_tokens=200, total_tokens=600),
                    latency_ms=1.0,
                )
            axiom_calls += 1
            return run_ab.LLMResponse(
                text="SettlementDecision.Approved",
                usage=run_ab.LLMUsage(prompt_tokens=800, completion_tokens=300, total_tokens=1100),
                latency_ms=1.0,
            )

        with tempfile.TemporaryDirectory(prefix="axiom_ab_budget_") as td:
            tmp = Path(td)
            rs_res = run_ab.run_rust_arm(task, PACK_DIR, cfg, failing_completer, tmp / "rust")
            ax_res = run_ab.run_axiom_arm(task, PACK_DIR, axiom_bin, cfg, failing_completer, tmp / "axiom")

        # Rust: call 0 uses 600 (<1000), call 1 uses 600 (total 1200 >= 1000) -> MUST stop (no call 2..4)
        self.assertEqual(rust_calls, 2)
        self.assertEqual(rs_res.llm_calls, 2)
        self.assertEqual(rs_res.total_tokens, 1200)
        self.assertTrue(rs_res.budget_exhausted)
        self.assertFalse(rs_res.local_pass)
        self.assertFalse(rs_res.hidden_pass)

        # Axiom: call 0 uses 1100 (>=1000) -> MUST stop immediately (no call 1..4)
        self.assertEqual(axiom_calls, 1)
        self.assertEqual(ax_res.llm_calls, 1)
        self.assertEqual(ax_res.total_tokens, 1100)
        self.assertTrue(ax_res.budget_exhausted)
        self.assertFalse(ax_res.local_pass)
        self.assertFalse(ax_res.hidden_pass)


class RealCompilerAndAxiomGradingTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.axiom_bin = locate_axiom_bin(None)

    def test_prompts_never_leak_hidden_or_reference_content(self) -> None:
        for tid in ("01_batch_settlement", "05_cross_module_pricing"):
            task = _load_task(tid)
            rust_prompt = run_ab.build_rust_user_prompt(task, PACK_DIR)
            axiom_prompt = run_ab.build_axiom_user_prompt(task, PACK_DIR)
            self.assertNotIn("hidden_acceptance", rust_prompt)
            self.assertNotIn("reference_solutions", rust_prompt)
            self.assertNotIn("hidden_acceptance", axiom_prompt)
            self.assertNotIn("reference_solutions", axiom_prompt)
            self.assertIn(task["axiom_hole_id"], axiom_prompt)
        # Multi-file task 05 includes support modules in both arms
        task05 = _load_task("05_cross_module_pricing")
        self.assertIn("retail.rs", run_ab.build_rust_user_prompt(task05, PACK_DIR))
        self.assertIn("wholesale.ax", run_ab.build_axiom_user_prompt(task05, PACK_DIR))

    def test_false_positive_detection_local_pass_hidden_fail(self) -> None:
        task = _load_task("01_batch_settlement")
        # Passes all 3 nominal local_tests.rs cases, but FAILS hidden_acceptance
        # (returns Approved for empty batch and checks reserve before insufficient balance).
        buggy_rust = """\
pub type Decimal = i64;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Account {
    pub id: i64,
    pub balance: Decimal,
    pub pending_debit: Decimal,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SettlementDecision {
    EmptyBatch,
    InsufficientBalance,
    ReserveBreached,
    Approved,
}

pub fn check_batch_settlement(accounts: Vec<Account>, min_reserve: Decimal) -> SettlementDecision {
    if accounts.iter().any(|a| a.pending_debit > a.balance) {
        SettlementDecision::InsufficientBalance
    } else if accounts.iter().any(|a| a.balance - a.pending_debit < min_reserve) {
        SettlementDecision::ReserveBreached
    } else {
        SettlementDecision::Approved
    }
}
"""
        cfg = run_ab.EvalConfig(
            provider="dry-run-plumbing",
            model="plumbing:fp-test",
            max_steps=1,
            max_total_tokens=12000,
            dry_run=True,
        )

        def completer(_arm: str, _sys: str, _usr: str, _step: int) -> run_ab.LLMResponse:
            return run_ab.LLMResponse(
                text=buggy_rust,
                usage=run_ab.LLMUsage(0, 0, 0),
                latency_ms=0.0,
            )

        with tempfile.TemporaryDirectory(prefix="axiom_ab_fp_") as td:
            res = run_ab.run_rust_arm(task, PACK_DIR, cfg, completer, Path(td))

        self.assertTrue(res.local_pass)
        self.assertFalse(res.hidden_pass)
        self.assertTrue(res.false_positive)
        summary = run_ab.summarize_arm([res], cfg)
        self.assertEqual(summary["false_positive_count"], 1)
        self.assertEqual(summary["false_positive_rate"], 1.0)

    def test_single_and_multifile_reference_grading_via_dry_run(self) -> None:
        tasks = [_load_task("01_batch_settlement"), _load_task("05_cross_module_pricing")]
        cfg = run_ab.EvalConfig(
            provider="dry-run-plumbing",
            model="plumbing:reference",
            max_steps=1,
            max_total_tokens=12000,
            dry_run=True,
            dry_run_strategy="reference",
        )
        report = run_ab.evaluate_tasks(
            tasks,
            PACK_DIR,
            self.axiom_bin,
            cfg,
            lambda t: run_ab.make_dry_run_completer(t, PACK_DIR, "reference"),
        )
        self.assertTrue(report["dry_run"])
        self.assertIn(run_ab.DRY_RUN_STAMP, report["mode"])
        self.assertEqual(report["summary"]["rust"]["local_pass_count"], 2)
        self.assertEqual(report["summary"]["rust"]["hidden_pass_count"], 2)
        self.assertEqual(report["summary"]["rust"]["false_positive_count"], 0)
        self.assertEqual(report["summary"]["axiom"]["local_pass_count"], 2)
        self.assertEqual(report["summary"]["axiom"]["hidden_pass_count"], 2)
        self.assertEqual(report["summary"]["axiom"]["false_positive_count"], 0)

        md = run_ab.render_markdown_report(report)
        self.assertIn(run_ab.DRY_RUN_STAMP, md)
        self.assertIn("N/A", md)

    def test_axiom_retry_receives_smt_obligation_feedback(self) -> None:
        task = _load_task("01_batch_settlement")
        ref_expr = (PACK_DIR / task["reference_axiom_expr"]).read_text(encoding="utf-8").strip()
        seen_prompts: list[str] = []

        def retry_completer(_arm: str, _sys: str, usr: str, step: int) -> run_ab.LLMResponse:
            seen_prompts.append(usr)
            text = "SettlementDecision.Approved" if step == 0 else ref_expr
            return run_ab.LLMResponse(
                text=text,
                usage=run_ab.LLMUsage(prompt_tokens=100, completion_tokens=50, total_tokens=150),
                latency_ms=1.0,
            )

        cfg = run_ab.EvalConfig(
            provider="openai-compat",
            model="retry-test",
            max_steps=2,
            max_total_tokens=12000,
        )
        with tempfile.TemporaryDirectory(prefix="axiom_ab_retry_") as td:
            res = run_ab.run_axiom_arm(task, PACK_DIR, self.axiom_bin, cfg, retry_completer, Path(td))

        self.assertEqual(res.steps_used, 2)
        self.assertTrue(res.local_pass)
        self.assertTrue(res.hidden_pass)
        self.assertFalse(res.false_positive)
        self.assertIn("ContractViolation", seen_prompts[1])
        self.assertIn("failed_obligations:", seen_prompts[1])
        self.assertEqual(res.total_tokens, 300)


if __name__ == "__main__":
    unittest.main(verbosity=2)
