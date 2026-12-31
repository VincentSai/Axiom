"""Offline checks of the public blind trace summary CLI."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
PINS = {"axiom": "1" * 64, "solver": "2" * 64}


def case(name, verdicts, stop, **changes):
    rounds = [dict(expression="SECRET", status="proved" if ok else "TypeError",
                   category="success" if ok else "candidate",
                   source_sha256=f"{index:064x}", failed_obligations=[])
              for index, ok in enumerate(verdicts)]
    row = dict(case=name, mode="external_agent", pins=PINS, agent_sha256="3" * 64,
               max_rounds=3, task_sha256="4" * 64, total_tokens=10, cost_usd=0.02,
               calls=len(rounds), rounds=rounds, stop_reason=stop)
    if stop == "accepted":
        row["host"] = dict(status="accepted", pins=PINS, source_sha256=rounds[-1]["source_sha256"],
                           cases=500 if name == "credit" else 20)
    return {**row, **changes}


def trace(*cases, run="SECRET"):
    return dict(schema_version=1, run_id=run, cases=list(cases))


class BlindSummary(unittest.TestCase):
    def summarize(self, *documents, valid=True):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            inputs = []
            for index, doc in enumerate(documents):
                path = root / f"SECRET{index}.json"
                path.write_text(json.dumps(doc), encoding="utf8")
                inputs.append(path)
            report, markdown = root / "report.json", root / "report.md"
            run = subprocess.run([sys.executable, HERE / "summarize_blind.py", *inputs,
                                  "--out-json", report, "--out-md", markdown], cwd=root,
                                 capture_output=True, timeout=15)
            self.assertEqual(run.returncode == 0, valid, run.stderr)
            if not valid:
                self.assertNotIn(b"SECRET", run.stderr)
                self.assertFalse(report.exists() or markdown.exists())
                return
            return json.loads(report.read_text("utf8")), markdown.read_text("utf8")

    def test_first_proof_repair_and_host_use_distinct_populations(self):
        batch = trace(case("credit", [True], "accepted"),
                      case("t02", [False, True], "accepted"),
                      case("t04", [False] * 3, "call_budget_exhausted"),
                      case("t06", [True], "host_rejected"))
        summary, md = self.summarize(batch)
        group, = summary["groups"]
        totals = group["summary"]
        self.assertEqual(totals["first_proof"], dict(numerator=2, denominator=4, value=0.5))
        self.assertEqual(totals["repair_success"], dict(numerator=1, denominator=2, value=0.5))
        self.assertEqual(totals["mean_repairs"], dict(numerator=3, denominator=2, value=1.5))
        self.assertEqual(totals["host_acceptance"], dict(numerator=2, denominator=4, value=0.5))
        self.assertEqual(totals["stop_reasons"]["host_rejected"], 1)
        self.assertIn("50.0% (1/2)", md)
        self.assertIn("1.50 (3/2)", md)
        self.assertIn("50.0% (2/4)", md)
        self.assertEqual({task["case"] for task in group["tasks"]}, {"credit", "t02", "t04", "t06"})

    def test_partial_runs_keep_spend_and_do_not_turn_into_failed_repairs(self):
        pending = case("t06", [], "not_run", total_tokens=0, cost_usd=0)
        del pending["task_sha256"]
        submission = dict(expression="SECRET", source_sha256="5" * 64)
        batch = trace(case("credit", [False], "interrupted", calls=2, cost_usd=0.03,
                           pending_candidate=submission),
                      case("t02", [], "infrastructure_error", calls=1, task_sha256=None,
                           total_tokens=None, cost_usd=None), pending)
        report, md = self.summarize(batch)
        totals = report["groups"][0]["summary"]
        self.assertEqual(totals["calls"], 3)
        self.assertEqual(totals["cost_usd"], dict(known=0.03, missing_cases=1))
        self.assertEqual(totals["total_tokens"], dict(known=10, missing_cases=1))
        self.assertEqual(totals["first_proof"]["denominator"], 1)
        self.assertEqual(totals["stop_reasons"], {"interrupted": 1, "infrastructure_error": 1, "not_run": 1})
        for key in ("repair_success", "mean_repairs", "host_acceptance"):
            self.assertEqual(totals[key], dict(numerator=0, denominator=0, value=None))
        self.assertIn("—", md)
        self.assertIn("0.03", md)
        self.assertIn("infrastructure_error", md)
        self.assertNotIn("SECRET", json.dumps(report) + md)

    def test_import_once_and_keep_evidence_settings_and_task_versions_separate(self):
        recorded = json.loads((HERE / "observed.json").read_text("utf8"))
        search = dict(mode="offline_search", pins=PINS, rounds=recorded["rounds"])
        accepted = case("credit", [True], "accepted", failure="/home/SECRET/key.txt")
        blind = trace(accepted)
        other = trace(dict(accepted, task_sha256="5" * 64), run="next")
        replay = trace(dict(accepted, mode="scripted_replay"), run="replay")
        generated = trace(dict(accepted, mode="offline_synthesis"), run="generated")
        unknown = trace(dict(accepted, mode="SECRET-PRIVATE-AGENT"), run="unknown")
        cheaper = trace(dict(accepted, max_rounds=1), run="other")
        summary, md = self.summarize(recorded, search, blind, blind, other, replay, generated, unknown, cheaper)
        self.assertEqual(summary["traces"], 8)
        groups = summary["groups"]
        self.assertCountEqual([g["evidence"] for g in groups],
                              ["supplied_mistake", "deterministic_search", "external_agent",
                               "scripted_replay", "offline_synthesis", "unknown", "external_agent"])
        external = next(g for g in groups if g["evidence"] == "external_agent" and g["max_rounds"] == 3)
        self.assertEqual(external["summary"]["cases"], 2)
        self.assertEqual(len(external["tasks"]), 2)
        self.assertEqual(len({item["run_sha256"] for item in external["observations"]}), 2)
        self.assertEqual(groups[0]["summary"]["repair_success"]["value"], 1)
        self.assertIsNone(groups[1]["summary"]["host_acceptance"]["value"])
        self.assertIn("scripted_replay", md)
        self.assertIn("supplied_mistake", md)
        for unsafe in ("SECRET", "balance + amount", "counter_example", "api_key", "/home/"):
            self.assertNotIn(unsafe, json.dumps(summary) + md)

    def test_unknown_solver_result_is_unproved_and_does_not_establish_repair_failure(self):
        item = case("credit", [False, False], "unproved")
        item["rounds"][-1].update(category="unproved", status="Unknown")
        summary, _ = self.summarize(trace(item))
        totals = summary["groups"][0]["summary"]
        self.assertEqual(totals["stop_reasons"], {"unproved": 1})
        self.assertEqual(totals["repair_success"]["denominator"], 0)
        self.assertEqual(totals["host_acceptance"]["denominator"], 1)
        legacy = dict(mode="offline_search", pins=PINS, rounds=[dict(status="Skipped", expression="x",
                      failed_obligations=[], source_sha256="7" * 64)])
        older, _ = self.summarize(legacy)
        observation, = older["groups"][0]["observations"]
        self.assertEqual(observation["first"], "unproved")
        self.assertEqual(observation["stop_reason"], "unrecorded")

    def test_conflicting_or_false_acceptance_cannot_enter_the_report(self):
        accepted = case("credit", [True], "accepted")
        proof, = accepted["rounds"]
        self.summarize(trace(accepted), trace(dict(accepted, total_tokens=20)), valid=False)
        self.summarize(trace(accepted, accepted), valid=False)
        self.summarize(dict(trace(accepted), schema_version=True), valid=False)
        for change in (dict(case="/SECRET/path"), dict(calls=True), dict(total_tokens=-1),
                       dict(cost_usd=-1), dict(max_rounds=0), dict(agent_sha256="SECRET"),
                       dict(stop_reason="SECRET"), dict(task_sha256=None),
                       dict(pending_candidate=dict(expression="SECRET", source_sha256="5" * 64)),
                       dict(stop_reason="interrupted"), dict(rounds=[]),
                       dict(rounds=[dict(proof, category="candidate")]),
                       dict(rounds=[dict(proof, failed_obligations=[{"id": "SECRET"}])]),
                       dict(host=dict(accepted["host"], cases=0)),
                       dict(host=dict(accepted["host"], source_sha256="f" * 64)),
                       dict(host=dict(accepted["host"], pins={}))):
            with self.subTest(change=change):
                self.summarize(trace(dict(accepted, **change)), valid=False)


if __name__ == "__main__":
    unittest.main()
