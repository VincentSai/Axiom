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

    def replay(self, task, candidates, *args):
        path = self.root / "script.json"
        path.write_text(json.dumps(candidates), encoding="utf8")
        return self.invoke("run_eval.py", "--mode", "ab", "--engine", "mock", "--dry-run-mock",
                           "--axiom-bin", os.environ["AXIOM_BIN"], "--arms", "axiom-hole",
                           "--task", task, "--replay-candidates", path,
                           "--max-steps", str(len(candidates)), *args)

    @unittest.skipUnless(os.getenv("AXIOM_BIN"), "set AXIOM_BIN to the built CLI")
    def test_credit_repair_recalls_exact_cap_and_overflow_models(self):
        doc, _ = self.replay("t03_safe_capped_credit", [
            "deposit", "if balance + deposit >= max_cap { max_cap } else { balance + deposit }", None,
        ], "--max-tokens-budget", "10000")
        row, = doc["results_by_arm"]["axiom-hole"]
        self.assertTrue(row["local_pass_final"] and row["hidden_oracle_passed"])
        first, second, third = row["history"]
        self.assertEqual([first["failure_kind"], second["failure_kind"]], ["smt_counterexample"] * 2)
        self.assertEqual(third["requested_completion_limit"],
                         10000 - first["total_tokens"] - second["total_tokens"] - third["prompt_tokens"])
        prompt = third["user_prompt"]
        self.assertNotIn("if deposit >= max_cap - balance", prompt)
        witnesses = json.loads(next(line.removeprefix("Confirmed witnesses ")
                                    for line in prompt.splitlines() if line.startswith("Confirmed witnesses ")))
        cap = next(w for w in witnesses if w["id"] == "safe_capped_credit::ensures_1")
        self.assertEqual(cap["kind"], {"EnsuresClause": 1})
        self.assertGreater(int(cap["inputs"]["deposit"]["value"]), int(cap["inputs"]["max_cap"]["value"]))
        overflow = next(w for w in witnesses if w["kind"] == "Overflow")
        self.assertTrue(overflow["id"].startswith("safe_capped_credit::"))
        b, d = (overflow["inputs"][key] for key in ("balance", "deposit"))
        self.assertEqual((b["kind"], d["kind"]), ("Int", "Int"))
        self.assertGreater(int(b["value"]) + int(d["value"]), 9223372036854775807)

    @unittest.skipUnless(os.getenv("AXIOM_BIN"), "set AXIOM_BIN to the built CLI")
    def test_witness_limit_preserves_overflow_and_reports_omissions(self):
        doc, _ = self.replay("t03_safe_capped_credit", [
            "if balance + deposit >= max_cap { max_cap } else { balance + deposit }",
            "deposit", "deposit + 1", "deposit + 2", "false",
        ])
        row, = doc["results_by_arm"]["axiom-hole"]
        final = row["history"][-1]["user_prompt"]
        self.assertIn("Omitted ", final)
        records = json.loads(next(line.removeprefix("Confirmed witnesses ")
                                  for line in final.splitlines() if line.startswith("Confirmed witnesses ")))
        self.assertEqual(len(records), 4)
        self.assertTrue(any(w["kind"] == "Overflow" for w in records))
        self.assertEqual(len({json.dumps(w, sort_keys=True) for w in records}), 4)
        self.assertNotIn("Counter-Example:", final)

    @unittest.skipUnless(os.getenv("AXIOM_BIN"), "set AXIOM_BIN to the built CLI")
    def test_nonconsecutive_ast_duplicate_costs_a_call_but_stops_before_resubmission(self):
        doc, md = self.replay("t03_safe_capped_credit", [
            "balance + 0", "balance - 0", " (( balance // unchanged\n + 0 )) ", None,
        ])
        row, = doc["results_by_arm"]["axiom-hole"]
        self.assertFalse(row["local_pass_final"] or row["hidden_oracle_passed"])
        self.assertEqual(row["stop_reason"], "stalled")
        self.assertEqual((row["model_calls"], row["strict_submissions"], row["duplicate_candidates"]), (3, 2, 1))
        first, other, duplicate = row["history"]
        self.assertFalse(duplicate["submitted"])
        self.assertEqual(duplicate["duplicate_of"], 1)
        self.assertEqual(duplicate["failure_kind"], first["failure_kind"])
        self.assertEqual(row["total_tokens"], first["total_tokens"] + other["total_tokens"] + duplicate["total_tokens"])
        self.assertEqual(doc["arm_summaries"]["axiom-hole"]["strict_submissions"], 2)
        self.assertIn("stalled", md)

    @unittest.skipUnless(os.getenv("AXIOM_BIN"), "set AXIOM_BIN to the built CLI")
    def test_same_syntax_error_stalls_on_second_attempt_without_extra_strategy(self):
        mistake = "match true { true => 1 _ => 0 }"
        for flag in ("--disable-repeat-hints", "--disable-repair-hint"):
            with self.subTest(flag=flag):
                doc, _ = self.replay("t03_safe_capped_credit", [mistake, mistake, None], flag)
                row, = doc["results_by_arm"]["axiom-hole"]
                self.assertEqual((row["stop_reason"], row["model_calls"], row["strategy_switches"]),
                                 ("stalled", 2, 0))
                self.assertEqual(row["strict_submissions"], 0)

    @unittest.skipUnless(os.getenv("AXIOM_BIN"), "set AXIOM_BIN to the built CLI")
    def test_last_call_exhaustion_precedes_stall_and_each_syntax_site_switches_once(self):
        doc, _ = self.replay("t03_safe_capped_credit", ["false", "(false)", None], "--max-steps", "2")
        row, = doc["results_by_arm"]["axiom-hole"]
        self.assertEqual((row["stop_reason"], row["model_calls"], row["strict_submissions"]),
                         ("call_budget_exhausted", 2, 1))
        a, b = "match true { true => 1 _ => 0 }", "match true { false => 1 _ => 0 }"
        doc, _ = self.replay("t03_safe_capped_credit", [a, b, a, b, a, None])
        row, = doc["results_by_arm"]["axiom-hole"]
        self.assertEqual((row["stop_reason"], row["model_calls"], row["strict_submissions"]),
                         ("stalled", 5, 0))
        self.assertEqual((row["strategy_switches"], row["repeated_errors"]), (2, 3))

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

    def test_repair_summary_keeps_calls_distinct_from_strict_submissions(self):
        row = dict(id="credit", local_pass_final=False, hidden_oracle_passed=False,
                   stop_reason="stalled", failure_category="stalled", steps=3, model_calls=3,
                   strict_submissions=2, duplicate_candidates=1, strategy_switches=0,
                   token_source="estimate", total_tokens=1771)
        doc, md = self.invoke("summarize_runs.py", self.write_report("stalled", [row], engine="mock"))
        group, = doc["groups"]
        self.assertEqual(group["stop_counts"], {"stalled": 1})
        self.assertEqual(group["result_counts"], {"stalled": 1})
        self.assertEqual((group["calls"], group["strict_submissions"], group["duplicate_candidates"],
                          group["tokens"]), (3, 2, 1, 1771))
        self.assertIn("stalled", md)
        self.assertIn("strict_submissions", md)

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

    @unittest.skipUnless(os.getenv("AXIOM_BIN"), "set AXIOM_BIN to the built CLI")
    def test_offline_matrix_varies_real_prompt_and_independent_ast_gate(self):
        doc, md = self.invoke("run_eval.py", "--mode", "ablation", "--axiom-bin", os.environ["AXIOM_BIN"],
                              "--engine", "mock", "--dry-run-mock")
        self.assertFalse(doc["is_real_llm"])
        self.assertIn("plumbing", md)
        self.assertTrue(doc["toolchain_pins"]["solver"])
        factors = {"baseline": (False, False), "hint_removed": (True, False),
                   "call_forbidden": (False, True), "joint_ablation": (True, True)}
        self.assertEqual(set(doc["results_by_arm"]), set(factors))
        pairs, source, ast = set(), set(), set()
        for arm, (removed, forbidden) in factors.items():
            row, = doc["results_by_arm"][arm]
            controls = doc["controls_by_arm"][arm]
            self.assertEqual((controls["disable_mul_div_floor_hint"], controls["forbid_mul_div_floor"]),
                             (removed, forbidden))
            pairs.add(row["pair_id"])
            source.add(row["task_digest"])
            ast.add(row["history"][0]["ast_digest"])
            self.assertTrue(row["hidden_oracle_passed"] and row["local_pass_final"])
            self.assertEqual((row["model_calls"], row["strict_submissions"], row["token_source"]),
                             (2 if forbidden else 1, 1, "estimate"))
            self.assertEqual((row["builtin_used"], row["builtin_blocked"]), (0, 1) if forbidden else (1, 0))
            for step in row["history"]:
                self.assertEqual("mul_div_floor" in step["system_prompt"], not removed)
            first = row["history"][0]
            self.assertTrue(first["uses_mul_div_floor"])
            if forbidden:
                self.assertEqual(first["failure_kind"], "ablation_forbidden_builtin")
                self.assertFalse(first["submitted"])
                self.assertFalse(row["history"][1]["uses_mul_div_floor"])
        self.assertEqual((len(pairs), len(source), len(ast)), (1, 1, 1))
        matrix_path = self.root / "matrix.json"
        matrix_path.write_text(json.dumps(doc), encoding="utf8")
        aggregate, summary = self.invoke("summarize_runs.py", matrix_path)
        panel, = aggregate["ablation"]["groups"]
        interaction = panel["comparisons"]["interaction"]
        self.assertEqual(interaction["paired"], 1)
        self.assertEqual(interaction["arms"]["call_forbidden"]["step_failures"],
                         {"ablation_forbidden_builtin": 1})
        self.assertIn("ablation_forbidden_builtin", summary)
        self.assertNotIn("Target Function", summary + json.dumps(aggregate))

    def cell(self, filename, removed, forbidden, passed, calls, tokens, **settings):
        meta = dict(schema_version=4, suite_name="suite", engine="mock", model="fixture", base_url=None,
                    protocol="ab", replay="script", is_real_llm=False, round_id="r1",
                    host_toolchain="rustc", toolchain_pins=dict(axiom="cli", solver="z3"),
                    repair_policy="p", temperature=0.2, timeout_secs=90, max_steps=5,
                    budget_mode="hard-preflight", max_tokens_budget=500,
                    ablation_controls=dict(disable_mul_div_floor_hint=removed,
                                           forbid_mul_div_floor=forbidden,
                                           disable_repair_hint=False, disable_repeat_hints=False,
                                           disable_v3_context=False))
        meta.update(settings)
        row = dict(id="t04", task_digest="task", pair_id=meta["round_id"], steps=calls,
                   hidden_oracle_passed=passed, local_pass_final=passed, total_tokens=tokens,
                   failure_category=None if passed else "type_error",
                   usage_reported=meta["is_real_llm"],
                   token_source="provider" if meta["is_real_llm"] else "estimate")
        return self.write_report(filename, [row], **meta)

    def test_paired_single_factor_deltas_and_difference_of_differences(self):
        paths = [self.cell("both", False, False, True, 1, 110),
                 self.cell("permission", True, False, False, 2, 140),
                 self.cell("hint", False, True, True, 3, 180),
                 self.cell("neither", True, True, True, 4, 160)]
        report, md = self.invoke("summarize_runs.py", *paths, paths[0])
        self.assertEqual(report["duplicates"], 1)
        panel, = report["ablation"]["groups"]
        comparisons = panel["comparisons"]
        self.assertEqual(set(comparisons), {"hint_when_allowed", "hint_when_forbidden",
                                            "permission_with_hint", "permission_without_hint", "interaction"})
        for name, passed, calls, tokens in [
                ("hint_when_allowed", 1, -1, -30), ("hint_when_forbidden", 0, -1, 20),
                ("permission_with_hint", 0, -2, -70), ("permission_without_hint", -1, -2, -20),
                ("interaction", 1, 0, -50)]:
            pair = comparisons[name]
            self.assertEqual(pair["paired"], 1)
            self.assertEqual(pair["delta"], dict(hidden_rate=passed, strict_rate=passed, calls=calls, tokens=tokens))
        minus_hint = comparisons["hint_when_allowed"]["arms"]["hint_removed"]
        self.assertEqual((minus_hint["hidden"], minus_hint["calls"], minus_hint["tokens"]), (0, 2, 140))
        self.assertEqual(minus_hint["failures"], {"type_error": 1})
        for term in ("interaction", "hint_when_allowed", "type_error", "-50", "causal"):
            self.assertIn(term, md)

    def test_unmatched_or_ambiguous_observations_never_complete_a_quartet(self):
        paths = [
            self.cell("both", False, False, True, 1, 110),
            self.cell("permission", True, False, False, 2, None),
            self.cell("drift", False, True, False, 1, 50, toolchain_pins=dict(axiom="other", solver="z3")),
            self.cell("other_mode", True, True, True, 3, 420, is_real_llm=True, engine="ollama", replay=None),
            self.cell("other_round", True, True, True, 3, 410, round_id="r2"),
            self.cell("ambiguous", None, True, False, 1, 50),
            self.cell("missing_pins", True, True, False, 2, 60, toolchain_pins=None)]
        report, md = self.invoke("summarize_runs.py", *paths)
        ablation = report["ablation"]
        self.assertEqual(ablation["excluded"], {"unknown_controls": 1, "missing_settings": 1})
        self.assertEqual(ablation["settings_conflicts"], 1)
        self.assertCountEqual([p["mode"] for p in ablation["groups"]], ["mock", "mock", "real"])
        complete = [pair for panel in ablation["groups"] for pair in panel["comparisons"].values()
                    if pair["paired"]]
        self.assertEqual(len(complete), 1)
        self.assertEqual((complete[0]["paired"], complete[0]["missing"]), (1, 1))
        self.assertIsNone(complete[0]["delta"]["tokens"])
        for panel in ablation["groups"]:
            self.assertIsNone(panel["comparisons"]["interaction"]["delta"]["hidden_rate"])
        for text in ("unknown_controls", "missing_settings", "settings conflicts", "unknown"):
            self.assertIn(text, md)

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
    def test_t07_repairs_keep_permissions_and_refer_only_to_current_rule(self):
        doc, _ = self.replay("t07_effect_sandbox", [
            "true", "total_capital(p)", "RiskFeed.fetch_score(p.id)",
            "execute_margin_flow(p, margin)", "std.fs.read(p.id)", None])
        row, = doc["results_by_arm"]["axiom-hole"]
        self.assertTrue(row["local_pass_final"] and row["hidden_oracle_passed"])
        self.assertEqual((row["model_calls"], row["strict_submissions"]), (6, 6))
        self.assertEqual([step["failure_kind"] for step in row["history"][:-1]],
                         ["type_error"] * 2 + ["effect_violation"] * 3)
        rules = ("return type", "specification-only", "pure function", "effectful helper", "external host")
        for step, rule in zip(row["history"][1:], rules):
            prompt = step["user_prompt"]
            self.assertIn("Allowed Effects: []", prompt)
            feedback = prompt.split("FAILURE FEEDBACK:")[1]
            self.assertIn(rule, feedback)
            for forbidden in ("std.fs.read", "RiskFeed", "execute_margin_flow"):
                self.assertNotIn(forbidden, prompt)
            self.assertNotIn("with [RiskFeed", feedback)

    @unittest.skipUnless(os.getenv("AXIOM_BIN"), "set AXIOM_BIN to the built CLI")
    def test_t06_nested_recurrence_targets_one_branch_then_rejects_wrong_transition(self):
        doc, _ = self.invoke("run_eval.py", "--mode", "t06", "--axiom-bin", os.environ["AXIOM_BIN"],
                             "--engine", "mock", "--dry-run-mock", "--t06-replay", "nested")
        for arm, calls in [("t06-single", 5), ("t06-split", 8)]:
            row, = doc["results_by_arm"][arm]
            self.assertEqual((row["stop_reason"], row["hidden_tests_passed"]), ("success", 22))
            self.assertEqual((row["model_calls"], row["strict_submissions"]), (calls, calls - 3))
            self.assertEqual((row["repeated_errors"], row["strategy_switches"]), (1, 1))
            a, b, again, wrong = row["history"][:4]
            self.assertNotEqual(a["site_id"], b["site_id"])
            self.assertEqual(again["site_id"], a["site_id"])
            self.assertNotIn("Minimal example", again["user_prompt"])
            self.assertIn("Minimal example", wrong["user_prompt"])
            self.assertIn("innermost", wrong["user_prompt"])
            self.assertIn("EscrowEvent.Fund", wrong["user_prompt"])
            self.assertNotIn("Minimal example", row["history"][4]["user_prompt"])
            self.assertEqual(wrong["failure_kind"], "smt_counterexample")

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
