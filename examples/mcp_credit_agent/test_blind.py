"""Offline acceptance at the blind runner, Agent protocol and summary CLI."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parent


@unittest.skipUnless(os.getenv("AXIOM_MCP_LOCK"), "set AXIOM_MCP_LOCK to a trusted lock")
class BlindRun(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.lock = Path(os.environ["AXIOM_MCP_LOCK"]).resolve()

    def run_case(self, *args, code=0):
        trace = self.root / "trace.json"
        result = subprocess.run(
            [sys.executable, HERE / "blind.py", "--lock", self.lock, "--out", trace, *args],
            cwd=self.root, capture_output=True, text=True, encoding="utf8", timeout=300,
        )
        self.assertEqual(result.returncode, code, result.stderr + result.stdout)
        return json.loads(trace.read_text("utf8"))["cases"]

    def test_missing_pinned_executable_records_every_case_without_calling_agent(self):
        lock = json.loads(self.lock.read_text("utf8"))
        lock["solver"]["path"] = str(self.root / "missing-private-solver")
        self.lock = self.root / "unusable.json"
        self.lock.write_text(json.dumps(lock), encoding="utf8")
        cases = self.run_case("--case", "all", code=1)
        self.assertEqual(len(cases), 5)
        for case in cases:
            self.assertEqual(case["stop_reason"], "infrastructure_error")
            self.assertEqual(case["failure"], "solver_pin_mismatch")
            self.assertEqual(case["calls"], 0)
            self.assertIsNone(case["pins"]["solver"])
        summary = self.root / "summary.json"
        subprocess.run([sys.executable, HERE / "summarize_blind.py", self.root / "trace.json",
                        "--out-json", summary, "--out-md", self.root / "summary.md"], check=True)
        report = json.loads(summary.read_text("utf8"))["groups"][0]["summary"]
        self.assertEqual(report["stop_reasons"], {"infrastructure_error": 5})
        self.assertEqual(report["host_acceptance"]["denominator"], 0)
        self.assertNotIn("missing-private", summary.read_text("utf8"))

    def test_credit_first_attempt_is_generated_and_independently_accepted(self):
        case, = self.run_case("--case", "credit")
        self.assertEqual(case["mode"], "offline_synthesis")
        self.assertEqual(case["calls"], 1)
        self.assertNotIn("pending_candidate", case)
        self.assertEqual(case["rounds"][0]["status"], "proved")
        self.assertEqual(case["stop_reason"], "accepted")
        self.assertEqual(case["host"]["cases"], 500)
        self.assertEqual(case["host"]["source_sha256"], case["rounds"][0]["source_sha256"])
        self.assertEqual(case["host"]["pins"], case["pins"])

    def test_lost_or_untrusted_reply_retains_submission_without_a_verdict(self):
        with patch.object(sys, "path", [str(HERE), *sys.path]):
            import blind
            from summarize_blind import markdown, summarize

        original = blind.ClientSession.call_tool
        for failure in ("TimeoutError", "timeout", "unconfirmed_toolchain"):
            with self.subTest(failure=failure):
                submitted = []

                async def intercept(client, name, arguments):
                    reply = await original(client, name, arguments)
                    if name == "check_candidate":
                        submitted.append(arguments["expr"])
                        if failure == "TimeoutError":
                            raise TimeoutError("/private/SECRET")
                        if failure == "timeout":
                            reply.structuredContent = dict(ok=False, proved=False, category="infrastructure",
                                                           status="timeout", reason="/private/SECRET")
                        else:
                            reply.structuredContent["solver"]["sha256"] = "0" * 64
                    return reply

                path = self.root / (failure + ".json")
                argv = ["blind.py", "--lock", str(self.lock), "--out", str(path)]
                with (patch.object(sys, "argv", argv),
                      patch.object(blind.ClientSession, "call_tool", intercept)):
                    self.assertEqual(blind.main(), 1)
                document = json.loads(path.read_text("utf8"))
                case, = document["cases"]
                self.assertEqual(case["stop_reason"], "infrastructure_error")
                self.assertEqual(case["failure"], failure)
                self.assertEqual(case["calls"], 1)
                self.assertEqual(case["rounds"], [])
                self.assertNotIn("host", case)
                expr, = submitted
                self.assertEqual(case["pending_candidate"]["expression"], expr)
                self.assertRegex(case["pending_candidate"]["source_sha256"], "^[0-9a-f]{64}$")
                self.assertEqual(case["pins"], blind.Toolchain(self.lock).pins)
                self.assertNotIn("SECRET", json.dumps(document))
                report = summarize([document])
                totals = report["groups"][0]["summary"]
                self.assertEqual(totals["calls"], 1)
                self.assertEqual(totals["first_proof"]["denominator"], 0)
                self.assertEqual(totals["host_acceptance"]["denominator"], 0)
                self.assertNotIn(expr, json.dumps(report) + markdown(report))

    def test_external_agent_sees_only_public_context_and_uses_rejection(self):
        agent = self.root / "probe.js"
        agent.write_text("""
function step(message) {
    if (typeof process !== "undefined" || typeof require !== "undefined" ||
        typeof fetch !== "undefined" || typeof importScripts !== "undefined") throw new Error();
    let read = false;
    try { require("node:fs").readFileSync("answers.json"); read = true; } catch {}
    if (read || /reference_expr|hidden_oracle|answers.json|observed.json|private.json|host|solution/.test(
            JSON.stringify(message))) throw new Error();
    if (!message.task) {
        if (Object.keys(message).length) throw new Error();
        return {tool:"extract_holes"};
    }
    const [b, a, c] = message.task.parameters.map(p => p.name);
    if (!message.rounds.length) return {tool:"check_candidate", expr:b+" + "+a};
    if (!message.rounds[0].failed_obligations.some(o =>
        o.kind === "Overflow" && o.outcome.Failed.counter_example_exact)) throw new Error();
    return {tool:"check_candidate", expr:"if "+a+" > "+c+" - "+b+" { "+c+" } else { "+b+" + "+a+" }"};
}
""", encoding="utf8")
        case, = self.run_case("--agent", agent, "--max-rounds", "2")
        self.assertEqual(case["mode"], "external_agent")
        self.assertEqual(case["calls"], 2)
        self.assertEqual([r["status"] for r in case["rounds"]], ["ContractViolation", "proved"])
        self.assertEqual(case["host"]["cases"], 500)

    def test_round_limit_retains_rejection_without_accepting(self):
        agent = self.root / "bad.js"
        agent.write_text('function step(m){return m.task ? {tool:"check_candidate",'
                         'expr:m.task.parameters[0].name} : {tool:"extract_holes"}}', encoding="utf8")
        case, = self.run_case("--agent", agent, "--max-rounds", "1", code=1)
        self.assertEqual(case["stop_reason"], "call_budget_exhausted")
        self.assertEqual(case["calls"], 1)
        self.assertTrue(case["rounds"][0]["failed_obligations"])
        self.assertNotIn("host", case)

    def test_forged_agent_verdict_is_rejected_and_recorded(self):
        agent = self.root / "forged.js"
        agent.write_text('function step(m){return m.task ? {tool:"check_candidate",'
                         'expr:"balance", proved:true, path:"../private.ax"} : {tool:"extract_holes"}}',
                         encoding="utf8")
        case, = self.run_case("--agent", agent, code=1)
        self.assertEqual(case["stop_reason"], "infrastructure_error")
        self.assertEqual(case["failure"], "unexpected_tool")
        self.assertEqual(case["calls"], 1)
        self.assertEqual(case["rounds"], [])
        self.assertNotIn("pending_candidate", case)
        self.assertNotIn("host", case)

    def test_five_isolated_business_cases_have_independent_rust_oracles(self):
        cases = self.run_case("--case", "all")
        self.assertEqual({c["case"]: c["host"]["cases"] for c in cases},
                         {"credit": 500, "t02": 20, "t04": 20, "t06": 22, "t07": 20})
        self.assertEqual(len({c["task_sha256"] for c in cases}), 5)
        for case in cases:
            self.assertEqual(case["stop_reason"], "accepted")
            self.assertEqual(case["rounds"][-1]["status"], "proved")
            self.assertEqual(case["host"]["source_sha256"], case["rounds"][-1]["source_sha256"])
            self.assertEqual(case["host"]["pins"], case["pins"])

    def test_five_bad_candidates_cannot_reach_host_acceptance(self):
        agent = self.root / "negative.js"
        agent.write_text("""
function step({task, rounds}) {
    if (!task) return {tool: "extract_holes"};
    if (rounds.length || JSON.stringify(task).includes("reference_expr")) throw new Error();
    const bad = {
        credit: "balance",
        t02_discount_expr: "0.0d",
        t04_tiered_fee_impl: "0",
        t06_escrow_transition_impl: "Err(EscrowError.InvalidTransition)",
        t07_reserve_margin_impl: "RiskFeed.fetch_score(p.id)"
    };
    return {tool:"check_candidate", expr:bad[task.hole_id]};
}
""", encoding="utf8")
        cases = self.run_case("--case", "all", "--agent", agent, "--max-rounds", "1", code=1)
        self.assertEqual(len(cases), 5)
        for case in cases:
            self.assertEqual(case["stop_reason"], "call_budget_exhausted", case)
            status = "EffectViolation" if case["case"] == "t07" else "ContractViolation"
            self.assertEqual(case["rounds"][0]["status"], status)
            self.assertNotIn("host", case)
