#!/usr/bin/env python3
"""Unit tests for healing-kind classification in examples/benchmark_llm/run_benchmark.py."""

from __future__ import annotations

import json
import sys
import unittest
from pathlib import Path

SCRIPT_DIR = Path(__file__).resolve().parent
if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

import run_benchmark  # noqa: E402


class TestHealingClassification(unittest.TestCase):
    def test_legacy_gpt_4o_mini_account_deposit_is_syntax_or_type(self) -> None:
        report = json.loads(
            (SCRIPT_DIR / "results_gpt_4o_mini_chatanywhere.json").read_text(encoding="utf-8")
        )
        metrics = run_benchmark.compute_metrics(report["results"])
        self.assertEqual(metrics["healing_lift_count"], 1)
        self.assertEqual(metrics["syntax_or_type_healed_count"], 1)
        self.assertEqual(metrics["smt_counterexample_healed_count"], 0)
        self.assertEqual(metrics["mixed_healed_count"], 0)

        deposit = next(r for r in report["results"] if r["id"] == "07_account_deposit")
        self.assertEqual(
            run_benchmark.classify_healing_kind(
                deposit["history"], deposit["pass_at_1"], deposit["healed_pass_at_k"]
            ),
            "syntax_or_type",
        )

    def test_legacy_gpt_4_1_mini_account_transfer_fee_is_syntax_or_type(self) -> None:
        report = json.loads(
            (SCRIPT_DIR / "results_gpt_4_1_mini_chatanywhere.json").read_text(encoding="utf-8")
        )
        metrics = run_benchmark.compute_metrics(report["results"])
        self.assertEqual(metrics["healing_lift_count"], 1)
        self.assertEqual(metrics["syntax_or_type_healed_count"], 1)
        self.assertEqual(metrics["smt_counterexample_healed_count"], 0)
        self.assertEqual(metrics["mixed_healed_count"], 0)

        transfer = next(r for r in report["results"] if r["id"] == "08_account_transfer_fee")
        self.assertEqual(
            run_benchmark.classify_healing_kind(
                transfer["history"], transfer["pass_at_1"], transfer["healed_pass_at_k"]
            ),
            "syntax_or_type",
        )

    def test_genuine_smt_counterexample_healing_and_markdown(self) -> None:
        results = [
            {
                "id": "14_overflow_safe_midpoint",
                "tier": 3,
                "category": "overflow_safe",
                "hole_id": "overflow_midpoint_impl",
                "pass_at_1": False,
                "healed_pass_at_k": True,
                "healing_kind": "smt_counterexample",
                "total_steps": 2,
                "latency_ms": 1200.0,
                "failure_category": None,
                "history": [
                    {
                        "step": 0,
                        "status": "REJECTED",
                        "failure_kind": "smt_counterexample",
                        "counter_example": '{"lo": 0.0, "hi": 1.0}',
                        "reason": "SMT counterexample found violating contract",
                        "proved": False,
                    },
                    {
                        "step": 1,
                        "status": "ACCEPTED",
                        "counter_example": None,
                        "reason": None,
                        "proved": True,
                    },
                ],
            }
        ]
        metrics = run_benchmark.compute_metrics(results)
        self.assertEqual(metrics["smt_counterexample_healed_count"], 1)
        self.assertEqual(metrics["syntax_or_type_healed_count"], 0)

        md = run_benchmark.render_markdown(
            {
                "is_real_llm": True,
                "timestamp_utc": "2026-12-30T00:00:00+00:00",
                "engine": "gemini",
                "model": "test-model",
                "max_steps": 3,
                "strict": True,
                "metrics": metrics,
                "results": results,
            }
        )
        self.assertIn("| SMT Counterexample Healed | 1 |", md)
        self.assertIn("| Syntax/Type Healed | 0 |", md)
        self.assertIn("PROVED (healed: smt_counterexample)", md)

    def test_mixed_healing_classification(self) -> None:
        history = [
            {
                "step": 0,
                "status": "REJECTED",
                "failure_kind": "parse_error",
                "counter_example": None,
                "reason": "Expression syntax parse error",
                "proved": False,
            },
            {
                "step": 1,
                "status": "REJECTED",
                "failure_kind": "smt_counterexample",
                "counter_example": '{"x": -1.0}',
                "reason": "SMT counterexample found violating contract",
                "proved": False,
            },
            {
                "step": 2,
                "status": "ACCEPTED",
                "counter_example": None,
                "reason": None,
                "proved": True,
            },
        ]
        self.assertEqual(run_benchmark.classify_healing_kind(history, False, True), "mixed")


if __name__ == "__main__":
    unittest.main()
