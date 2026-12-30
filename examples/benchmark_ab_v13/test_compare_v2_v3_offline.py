#!/usr/bin/env python3
"""Unit tests for the offline HoleTask v2 vs v3 prompt comparator."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

PACK_DIR = Path(__file__).resolve().parent
if str(PACK_DIR) not in sys.path:
    sys.path.insert(0, str(PACK_DIR))

import compare_v2_v3_offline as cmp_mod  # noqa: E402
from validate_pack import locate_axiom_bin  # noqa: E402


class TestOfflineV2V3Comparator(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.axiom_bin = locate_axiom_bin(None)

    def test_ab_v13_pack_extracts_all_8_holes_and_prunes_monotonically(self) -> None:
        rows = cmp_mod.evaluate_pack("ab_v13", self.axiom_bin)
        self.assertEqual(len(rows), 8)
        for row in rows:
            self.assertLessEqual(
                row.v3_helper_count,
                row.v2_helper_count,
                f"v3 helper count must not exceed unpruned v2 for {row.task_id}",
            )
            self.assertGreater(row.v3_chars, 0)
            self.assertGreater(row.fullfile_chars, 0)

        summary = cmp_mod.summarize_pack(rows)
        self.assertLess(
            summary["v3_chars"],
            summary["fullfile_chars"],
            "HoleTask v3 prompt should be smaller than full-file ab_v13 prompt in aggregate",
        )

    def test_repair_hint_probes_return_structured_kind_and_hint(self) -> None:
        probes = cmp_mod.probe_repair_hints(self.axiom_bin)
        self.assertEqual(len(probes), 4)
        for p in probes:
            self.assertNotEqual(p["exit_code"], 0, f"trap {p['label']} must fail closed")
            self.assertTrue(p["error_kind"], f"trap {p['label']} missing error_kind: {p}")
            self.assertTrue(p["repair_hint"], f"trap {p['label']} missing repair_hint: {p}")

    def test_markdown_includes_disclaimer_summary_and_escrow_excerpt(self) -> None:
        report = cmp_mod.build_report("ab_v13", self.axiom_bin)
        md = cmp_mod.render_markdown(report)
        self.assertIn("ZERO LLM API CALLS", md)
        self.assertIn("Aggregate Summary", md)
        self.assertIn("08_cross_module_escrow", md)
        self.assertIn("repair_hint", md)


if __name__ == "__main__":
    unittest.main(verbosity=2)
