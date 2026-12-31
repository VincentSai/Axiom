"""Aggregate offline Axiom reports without copying prompts, errors, or file paths."""
import argparse
from collections import Counter, defaultdict
from decimal import Decimal
import hashlib
import json
import math
from pathlib import Path
import re

if __package__:
    from . import benchmark_evidence as evidence
else:
    import benchmark_evidence as evidence


def digest(value):
    data = json.dumps(value, sort_keys=True, separators=(",", ":")).encode()
    return hashlib.sha256(data).hexdigest()[:20]


def label(value):
    if value is None:
        return "unknown"
    if (isinstance(value, str) and re.fullmatch(r"[a-zA-Z0-9_.:/+-]{1,80}", value)
            and not re.search(r"sk-|AIza|secret|token|bearer|password|api.key", value, re.I)):
        return value
    return "id-" + digest(value)


def count(value):
    return value if type(value) is int and value >= 0 else None


BASE_SETTINGS = ("suite_name", "engine", "model", "budget_mode", "max_steps",
                 "max_tokens_budget", "temperature", "timeout_secs", "ablation_controls")


def fixed_settings(doc):
    return {key: doc.get(key) for key in BASE_SETTINGS + (
        "protocol", "replay", "schema_version", "base_url", "toolchain_pins", "host_toolchain",
        "repair_policy", "controls_by_arm", "endpoint_digest", "seed", "price_input_per_1m", "price_output_per_1m")}


def configuration(doc, source):
    cfg = dict(fixed_settings(doc), feedback_mode=doc.get("feedback_mode"))
    mode = "unclassified"
    if doc.get("is_real_llm") is False or doc.get("engine") == "mock" or doc.get("replay"):
        mode = "mock"
    elif doc.get("is_real_llm") is True:
        mode = "real"
    cfg["mode"] = mode
    if any(k not in doc for k in BASE_SETTINGS) or mode == "unclassified":
        cfg["isolated"] = source
    return dict(config=digest(cfg), model=label(doc.get("model")), mode=mode,
                feedback_mode=label(doc.get("feedback_mode")),
                engine=label(doc.get("engine")), budget_mode=label(doc.get("budget_mode")),
                max_steps=count(doc.get("max_steps")) or None, max_tokens=count(doc.get("max_tokens_budget")) or None,
                schema=count(doc.get("schema_version", 1)) or None, protocol=label(doc.get("protocol")))


def complete_hole_history(row, mode):
    """Validate schema 5 once for ordinary, ablation and feedback summaries."""
    history = row.get("history")
    if (mode not in ("full", "compact") or row.get("feedback_mode") != mode
            or not isinstance(history, list) or not all(isinstance(h, dict) for h in history)
            or len(history) != count(row.get("model_calls")) or len(history) != count(row.get("steps"))):
        return False
    holes = row.get("hole_ids")
    if (not isinstance(holes, list) or not holes or not all(isinstance(h, str) and h for h in holes)
            or len(set(holes)) != len(holes)):
        return False
    # An initial attempt has no feedback. A new hole can start only after
    # a strict acceptance of the current hole, including on split tasks.
    solved = 0
    attempt = 1
    repairs = []
    for h in history:
        size = count(h.get("prompt_bytes"))
        feedback = count(h.get("feedback_bytes"))
        if (solved >= len(holes) or h.get("hole_id") != holes[solved] or count(h.get("step")) != attempt
                or not size or feedback is None or feedback > size or bool(feedback) != (attempt > 1)
                or h.get("feedback_mode") != (mode if attempt > 1 else None)):
            return False
        if attempt > 1:
            repairs.append(h)
        if h.get("proved") is True:
            if h.get("status") != "ACCEPTED" or h.get("submitted") is not True:
                return False
            solved += 1
            attempt = 1
        else:
            attempt += 1
    if (type(row.get("local_pass_final")) is not bool or type(row.get("hidden_oracle_passed")) is not bool
            or row["local_pass_final"] and solved != len(holes)
            or row["hidden_oracle_passed"] and (
                not row["local_pass_final"] or not count(row.get("hidden_tests_passed"))
                or count(row.get("hidden_tests_failed")) != 0 or row.get("failure_category") is not None
                or row.get("interrupted"))):
        return False
    if (len(repairs) != count(row.get("repair_calls"))
            or sum(h["prompt_bytes"] for h in history) != count(row.get("prompt_bytes"))
            or sum(h["prompt_bytes"] for h in repairs) != count(row.get("repair_prompt_bytes"))
            or sum(h["feedback_bytes"] for h in repairs) != count(row.get("feedback_bytes"))):
        return False
    return True


def sample(row, source, round_id, config, arm, maximum, complete):
    def flag(key):
        return row[key] if complete and type(row.get(key)) is bool else None

    # Reject partial positive rows. An interrupted observation has no measured outcome.
    hidden = flag("hidden_oracle_passed")
    if (hidden and evidence.execution_mode(arm) != "whole_module" and not flag("local_pass_final")):
        hidden = None
    mock = {"mock": True, "real": False}.get(config["mode"])
    legacy_mode = config["budget_mode"] if config["schema"] in (1, 2) else None
    sample_evidence = evidence.observation(row, arm, maximum, mock, hidden, legacy_budget_mode=legacy_mode)
    if evidence.interrupted(row, sample_evidence["result_class"]):
        hidden = None
    history = row.get("history")
    repeats = count(row.get("repeated_errors"))
    errors = None
    step_failures = None
    if isinstance(history, list) and all(isinstance(h, dict) for h in history):
        step_failures = Counter(evidence.axiom_step_failure(h) for h in history
                                if not h.get("proved") and (h.get("status") or h.get("failure_kind") or h.get("error_kind")))
        if repeats is not None:
            errors = step_failures["parse_error"]
            if errors < repeats:
                errors = repeats = None
    return dict(source=source, round=round_id, hidden=hidden,
                first=flag("local_pass_at_1"), final=flag("local_pass_final"),
                budget=flag("budget_exhausted"), calls=count(row.get("steps")),
                stop_reason=(row["stop_reason"] if row.get("stop_reason") in evidence.FAILURES | {"success"}
                             else "unknown"),
                strict_submissions=count(row.get("strict_submissions")),
                duplicate_candidates=count(row.get("duplicate_candidates")),
                **sample_evidence, repeats=repeats, parse_errors=errors, step_failures=step_failures,
                switches=count(row.get("strategy_switches")))


# Signed contrasts. Only the interaction requires all four observations in the same round.
CONTRASTS = {
    "hint_when_allowed": {"baseline": 1, "hint_removed": -1},
    "hint_when_forbidden": {"call_forbidden": 1, "joint_ablation": -1},
    "permission_with_hint": {"baseline": 1, "call_forbidden": -1},
    "permission_without_hint": {"hint_removed": 1, "joint_ablation": -1},
    "interaction": {"baseline": 1, "hint_removed": -1, "call_forbidden": -1, "joint_ablation": 1},
}


def contrast(rounds, weights):
    paired = [r for r in rounds if all(arm in r and r[arm]["hidden"] is not None
                                       and r[arm]["final"] is not None for arm in weights)]
    n = len(paired)
    arms = {}
    for arm in weights:
        rows = [r[arm] for r in paired]
        metrics = {}
        for field in ("hidden", "final", "calls", "tokens"):
            values = [r[field] for r in rows]
            metrics[field] = sum(values) if values and None not in values else None
        failures = Counter(r["result_class"] for r in rows if not r["hidden"])
        steps = Counter()
        for r in rows:
            if r["step_failures"] is None:
                steps = None
                break
            steps.update(r["step_failures"])
        arms[arm] = dict(**metrics, failures=dict(failures), step_failures=dict(steps) if steps is not None else None,
                         token_sources=dict(Counter(r["token_source"] for r in rows)))

    def difference(metric):
        if not n or any(arms[arm][metric] is None for arm in weights):
            return None
        return sum(weight * arms[arm][metric] for arm, weight in weights.items()) / n

    return dict(paired=n, missing=len(rounds)-n, arms=arms, weights=weights,
                delta=dict(hidden_rate=difference("hidden"), strict_rate=difference("final"),
                           calls=difference("calls"), tokens=difference("tokens")))


class AblationPairs:
    def __init__(self):
        self.settings = {}
        self.rounds = defaultdict(lambda: defaultdict(dict))
        self.excluded = Counter()
        self.configurations = defaultdict(set)
        self.duplicates = 0

    def add(self, doc, row, config, arm, controls, result):
        if arm != "axiom-hole" and arm not in evidence.MATRIX:
            return
        condition = evidence.ablation(controls, arm)
        if condition == "unknown" or arm in evidence.MATRIX and condition != arm:
            self.excluded["unknown_controls"] += 1
            return
        fixed = {k: v for k, v in controls.items() if k not in
                 ("disable_mul_div_floor_hint", "forbid_mul_div_floor")}
        metadata = {k: doc.get(k) for k in (
            "schema_version", "protocol", "suite_name", "base_url", "engine", "model", "replay",
            "toolchain_pins", "host_toolchain", "repair_policy", "temperature", "timeout_secs",
            "budget_mode", "max_tokens_budget", "max_steps", "seed", "feedback_mode", "endpoint_digest")}
        pins = doc.get("toolchain_pins")
        temperature = doc.get("temperature")
        if (not row.get("pair_id") or not doc.get("round_id") or not row.get("task_digest")
                or not isinstance(pins, dict) or not pins.get("axiom") or not pins.get("solver")
                or not all(doc.get(k) for k in ("protocol", "schema_version", "suite_name", "engine",
                                                "model", "repair_policy", "host_toolchain"))
                or not all(type(fixed.get(k)) is bool for k in ("disable_repair_hint", "disable_v3_context",
                                                                "disable_repeat_hints"))
                or type(temperature) not in (int, float) or not math.isfinite(temperature)
                or not count(doc.get("max_steps")) or not count(doc.get("timeout_secs"))
                or doc.get("budget_mode") not in ("hard-preflight", "soft-between-steps")
                or "max_tokens_budget" not in doc
                or doc["max_tokens_budget"] is not None and not count(doc["max_tokens_budget"])
                or config["mode"] == "unclassified"
                or doc.get("engine") == "openai-compat" and not doc.get("endpoint_digest")
                or config["mode"] == "mock" and (doc.get("is_real_llm") is not False or not doc.get("replay"))):
            self.excluded["missing_settings"] += 1
            return
        group = digest([row["id"], row.get("task_digest"), config["mode"], fixed, metadata])
        self.settings[group] = dict(config=group, task=label(row["id"]), model=config["model"], mode=config["mode"])
        key = digest([doc["round_id"], row["pair_id"]])
        self.configurations[(row["id"], key, config["mode"])].add(group)
        cells = self.rounds[group][key]
        if condition in cells:
            def metrics(observation):
                return {k: v for k, v in observation.items() if k not in ("source", "round")}
            if metrics(cells[condition]) != metrics(result):
                raise SystemExit("Conflicting ablation observations for one condition and paired round")
            self.duplicates += 1
            return
        cells[condition] = result

    def report(self):
        groups = []
        for group, entries in sorted(self.rounds.items()):
            comparisons = {name: contrast(list(entries.values()), weights) for name, weights in CONTRASTS.items()}
            missing = {key: sorted(set(evidence.MATRIX) - set(cells)) for key, cells in entries.items()
                       if set(cells) != set(evidence.MATRIX)}
            groups.append(dict(**self.settings[group], comparisons=comparisons, missing_cells=missing))
        return dict(groups=groups, excluded=dict(self.excluded), duplicates=self.duplicates,
                    settings_conflicts=sum(len(settings) > 1 for settings in self.configurations.values()))


def reported_cost(doc, row, source):
    """Only bill reconciled provider measurements at explicit per-million prices."""
    if source != "provider":
        return None
    prices = (doc.get("price_input_per_1m"), doc.get("price_output_per_1m"))
    if any(type(p) not in (int, float) or not math.isfinite(p) or p < 0 for p in prices):
        return None
    inputs, outputs = row.get("prompt_tokens"), row.get("completion_tokens")
    if count(inputs) is None or count(outputs) is None or inputs + outputs != row["total_tokens"]:
        return None
    for step in row["history"]:
        prompt, completion = count(step.get("prompt_tokens")), count(step.get("completion_tokens"))
        if (prompt is None or completion is None or step.get("usage_reported") is not True
                or prompt + completion != count(step.get("total_tokens"))):
            return None
    if (sum(step["prompt_tokens"] for step in row["history"]) != inputs
            or sum(step["completion_tokens"] for step in row["history"]) != outputs):
        return None
    return (Decimal(str(prices[0])) * inputs + Decimal(str(prices[1])) * outputs) / 1_000_000


def feedback_totals(rows):
    def total(field):
        values = [item[field] for item in rows]
        return sum(values) if None not in values else None

    completed = [row for row in rows if row["hidden"] is not None and row["final"] is not None]
    strict = sum(row["final"] for row in completed)
    hosts = sum(row["hidden"] for row in completed)
    tokens = total("tokens")
    cost = total("cost")
    return dict(runs=len(rows), completed=len(completed), interrupted=len(rows)-len(completed),
                calls=total("calls"), repair_calls=total("repair_calls"),
                prompt_bytes=total("prompt_bytes"), repair_prompt_bytes=total("repair_prompt_bytes"),
                feedback_bytes=total("feedback_bytes"), strict_passes=strict, host_passes=hosts,
                repair_rate=strict / len(completed) if completed else None,
                token_sources=dict(Counter(row["token_source"] for row in rows)),
                known_tokens=total("known_tokens"),
                tokens=tokens, tokens_per_success=tokens / hosts if hosts and tokens is not None else None,
                usd_per_success=float(cost / hosts) if hosts and cost is not None else None)


class FeedbackPairs:
    def __init__(self):
        self.settings = {}
        self.rounds = defaultdict(lambda: defaultdict(dict))
        self.unmatched = []

    def exclude(self, row, reason):
        self.unmatched.append(dict(task=row["task"], arm=row["arm"], source=row["source"],
                                   feedback=row["feedback"], reason=reason, calls=row["calls"],
                                   token_source=row["token_source"], tokens=row["tokens"]))

    @staticmethod
    def invalid(doc, row, config, complete):
        def sha(value):
            return isinstance(value, str) and re.fullmatch("[a-f0-9]{64}", value)

        controls = doc.get("ablation_controls")
        pins = doc.get("toolchain_pins")
        required = ("protocol", "schema_version", "suite_name", "model", "engine", "repair_policy",
                    "round_id", "max_steps", "timeout_secs")
        if (not complete or not all(doc.get(key) for key in required)
                or not row.get("pair_id")
                or not sha(row.get("task_digest")) or not sha(doc.get("host_toolchain"))
                or not isinstance(pins, dict) or not all(sha(pins.get(k)) for k in ("axiom", "solver"))
                or not isinstance(controls, dict) or not all(type(controls.get(k)) is bool for k in (
                    "disable_v3_context", "disable_repeat_hints", "disable_repair_hint",
                    "disable_mul_div_floor_hint", "forbid_mul_div_floor"))
                or type(doc.get("temperature")) not in (float, int) or not math.isfinite(doc["temperature"])
                or not count(doc["max_steps"]) or not count(doc["timeout_secs"])
                or "max_tokens_budget" not in doc or doc.get("budget_mode") not in
                    ("hard-preflight", "soft-between-steps")
                or doc["max_tokens_budget"] is not None and not count(doc["max_tokens_budget"])
                or config["mode"] == "unclassified"
                or config["mode"] == "mock" and (doc.get("is_real_llm") is not False or not doc.get("replay"))
                or config["mode"] == "real" and not sha(doc.get("endpoint_digest"))):
            return "incomplete"
        first = row.get("first_failure")
        if first is None:
            return "no_initial_rejection"
        if (not isinstance(first, dict) or not count(first.get("call")) or not first.get("hole_id")
                or first.get("source") not in ("strict_parse", "pool_submit", "builtin_gate")
                or not sha(first.get("candidate_digest")) or not sha(first.get("diagnostic_digest"))):
            return "incomplete"
        history = row["history"]
        if first["call"] > len(history) or row.get("local_pass_at_1") is not False:
            return "incomplete"
        start = history[first["call"]-1]
        if (start.get("status") != "REJECTED" or start.get("proved") is not False
                or start.get("failure_kind") != first.get("kind") or not first.get("kind")
                or start.get("hole_id") != first["hole_id"]
                or any(h.get("proved") is not True for h in history[:first["call"]-1])):
            return "incomplete"
        return None

    def add(self, doc, row, config, arm, result, complete):
        mode = doc.get("feedback_mode")
        if arm not in ("axiom-hole", "t06-single", "t06-split") or "feedback_mode" not in doc:
            return
        reading = dict(result, task=label(row["id"]), arm=arm, feedback=label(mode))
        problem = self.invalid(doc, row, config, complete)
        if problem:
            self.exclude(reading, problem)
            return
        fixed = fixed_settings(doc)
        group = digest([row["id"], arm, row["task_digest"], config["mode"], fixed])
        self.settings[group] = dict(config=group, arm=arm, task=label(row["id"]),
                                    model=config["model"], mode=config["mode"])
        key = digest([row["id"], arm, doc["round_id"], row["pair_id"]])
        reading["initial"] = digest(row["first_failure"])
        measured = [h["total_tokens"] for h in row["history"]
                    if count(h.get("total_tokens")) is not None
                    and (config["mode"] == "mock" or h.get("usage_reported") is True)]
        reading["known_tokens"] = sum(measured)
        if len(measured) != len(row["history"]) or sum(measured) != reading["tokens"]:
            reading.update(token_source="unknown", tokens=None)
        reading["cost"] = reported_cost(doc, row, reading["token_source"])
        for name in ("repair_calls", "prompt_bytes", "repair_prompt_bytes", "feedback_bytes"):
            reading[name] = count(row.get(name))
        self.rounds[key][group].setdefault(mode, []).append(reading)

    def report(self):
        paired = defaultdict(list)
        for variants in self.rounds.values():
            for group, cells in variants.items():
                if any(len(values) != 1 for values in cells.values()):
                    problem = "ambiguous"
                elif len(cells) != 2:
                    problem = "settings_mismatch" if len(variants) > 1 else "missing_partner"
                elif cells["full"][0]["initial"] != cells["compact"][0]["initial"]:
                    problem = "first_failure_mismatch"
                else:
                    paired[group].append({mode: rows[0] for mode, rows in cells.items()})
                    continue
                for rows in cells.values():
                    for row in rows:
                        self.exclude(row, problem)
        groups = []
        for group, pairs in sorted(paired.items()):
            full = feedback_totals([p["full"] for p in pairs])
            compact = feedback_totals([p["compact"] for p in pairs])
            saved = (full["tokens"] - compact["tokens"] if pairs and
                     None not in (full["tokens"], compact["tokens"]) else None)
            groups.append(dict(**self.settings[group], paired=len(pairs), full=full, compact=compact,
                               saved_tokens=saved))
        return dict(groups=groups, paired=sum(g["paired"] for g in groups),
                    unpaired=dict(Counter(row["reason"] for row in self.unmatched)), unmatched=self.unmatched)


def summarize(key, rows):
    def fraction(field):
        values = [r[field] for r in rows if r["hidden"] is not None and r[field] is not None]
        return [sum(values), len(values)]

    def total(field):
        return sum(r[field] for r in rows) if all(r[field] is not None for r in rows) else None

    hidden = fraction("hidden")
    tokens = total("tokens")
    return dict(**key, runs=len(rows), interrupted=len(rows)-hidden[1],
                execution_mode=rows[0]["execution_mode"],
                budget_counts=dict(Counter(row["budget_status"] for row in rows)),
                result_counts=dict(Counter(row["result_class"] for row in rows)),
                stop_counts=dict(Counter(row["stop_reason"] for row in rows)),
                strict_submissions=total("strict_submissions"), duplicate_candidates=total("duplicate_candidates"),
                first=fraction("first"), final=fraction("final"), hidden=hidden,
                repeat=[total("repeats"), total("parse_errors")], switches=total("switches"),
                budget_exhausted=total("budget"), calls=total("calls"), tokens=tokens,
                tokens_per_success=tokens / hidden[0] if hidden[0] and tokens is not None else None,
                rounds=sorted(rows, key=lambda r: (r["round"], r["source"])))


def aggregate(paths):
    groups = defaultdict(list)
    pairs = AblationPairs()
    feedback = FeedbackPairs()
    keys, seen = {}, {}
    duplicates = unreadable = 0
    for path in paths:
        try:
            doc = json.loads(path.read_text(encoding="utf-8-sig"))
        except (OSError, ValueError):
            unreadable += 1
            continue
        if not isinstance(doc, dict) or not isinstance(doc.get("results_by_arm"), dict):
            unreadable += 1
            continue
        source = digest(doc)
        config = configuration(doc, source)
        # Only an explicit JSON null records an unlimited budget.
        maximum = doc.get("max_tokens_budget", "unknown")
        stamp = doc.get("run_id") or doc.get("timestamp_utc") or source
        round_id = label(stamp)
        if not doc["results_by_arm"]:
            unreadable += 1
        for arm, rows in doc["results_by_arm"].items():
            if not isinstance(rows, list) or not rows:
                unreadable += 1
                continue
            for row in rows:
                if not isinstance(row, dict) or not isinstance(row.get("id"), str):
                    unreadable += 1
                    continue
                group = digest([config, arm, row["id"], row.get("task_digest")])
                identity = (group, digest([stamp, doc.get("round_id"), row.get("pair_id")]))
                if identity in seen:
                    if seen[identity] != digest(row):
                        raise SystemExit("Conflicting observations for the same task, arm and round")
                    duplicates += 1
                    continue
                seen[identity] = digest(row)
                by_arm = doc.get("controls_by_arm")
                controls = by_arm.get(arm) if arm in evidence.MATRIX and isinstance(by_arm, dict) else doc.get("ablation_controls")
                keys[group] = dict(**config, arm=label(arm), task=label(row["id"]),
                                   mul_div_floor=evidence.ablation(controls, arm),
                                   budget_method=evidence.budget_method(config["budget_mode"], maximum))
                current_holes = config["schema"] == 5 and evidence.execution_mode(arm) == "sequential_holes"
                complete = not current_holes or complete_hole_history(row, doc.get("feedback_mode"))
                result = sample(row, source, round_id, config, arm, maximum, complete)
                groups[group].append(result)
                if complete:
                    pairs.add(doc, row, config, arm, controls, result)
                elif arm in evidence.MATRIX or arm == "axiom-hole":
                    pairs.excluded["incomplete_evidence"] += 1
                feedback.add(doc, row, config, arm, result, complete and current_holes)
    return dict(duplicates=duplicates, unreadable_or_incomplete=unreadable, ablation=pairs.report(),
                feedback=feedback.report(),
                groups=[summarize(keys[g], groups[g]) for g in sorted(groups)])


def markdown(report):
    def show(v):
        if isinstance(v, list):
            return "/".join(map(show, v))
        if isinstance(v, bool):
            return "yes" if v else "no"
        return str(v) if v is not None else "unknown"

    def table(rows, fields):
        return [" | ".join(fields), " | ".join(["---"] * len(fields))] + [
            " | ".join(show(row[k]) for k in fields) for row in rows]

    lines = ["# Offline observations", "",
             "Rates use completed task runs with known outcomes. Repeat counts same-site "
             "errors per parse failure within a hole (consecutive only on legacy runs). Zero denominators give no rate.",
             "Cost includes all attempts, including failures and interruptions. Mock tokens are estimates. "
             "A single round cannot establish an advantage.", "",
             "Estimated prompt preflight can overshoot. Hidden grades include historical overruns. "
             "joint_ablation changes both the hint and permission to call mul_div_floor. "
             "Sequential hole attempts provide no concurrency speedup measurement.", "",
             f"Duplicates {report['duplicates']}, unreadable or incomplete entries {report['unreadable_or_incomplete']}."]
    for g in report["groups"]:
        target = "unlimited" if g["budget_method"] == "unlimited" else show(g["max_tokens"])
        lines += ["", f"## {g['task']} / {g['arm']} / {g['mode']} / {g['model']}", "",
                  f"{g['engine']} · {g['budget_mode']} · protocol {g['protocol']} · schema {show(g['schema'])} "
                  f"· config {g['config']} · steps {show(g['max_steps'])} · tokens {target}", "",
                  f"Execution {g['execution_mode']} · budget {g['budget_method']} · mul_div_floor {g['mul_div_floor']} · feedback {g['feedback_mode']}", "",
                  f"Outcomes {g['result_counts']} · budgets {g['budget_counts']} · stops {g['stop_counts']}", ""]
        lines += table([g], "runs interrupted first final hidden repeat switches budget_exhausted calls strict_submissions duplicate_candidates tokens tokens_per_success".split())
        lines += [""] + table(g["rounds"], "round source first final hidden result_class stop_reason budget_status calls strict_submissions duplicate_candidates token_source tokens repeats parse_errors switches".split())
    lines += ["", "## Paired repair feedback", "",
              "Savings subtract compact from full. Rates count completed repairs. "
              "Cost per success divides all paired usage by host acceptances.", ""]
    feedback = report["feedback"]
    lines += [f"Pairs {feedback['paired']} · Unpaired observations {feedback['unpaired']}", ""]
    if feedback["unmatched"]:
        lines += table(feedback["unmatched"], "task arm source feedback reason calls token_source tokens".split()) + [""]
    for panel in feedback["groups"]:
        lines += [f"### {panel['task']} / {panel['arm']} / {panel['mode']} / {panel['model']} / {panel['config']}", "",
                  f"Paired rounds {panel['paired']} · Tokens saved {show(panel['saved_tokens'])}", ""]
        lines += table([dict(feedback=name, **panel[name]) for name in ("full", "compact")],
                       "feedback completed interrupted calls repair_calls prompt_bytes repair_prompt_bytes feedback_bytes strict_passes host_passes repair_rate token_sources known_tokens tokens tokens_per_success usd_per_success".split())
    lines += ["", "## Paired mul_div_floor observations", "",
              "Hint contrasts subtract hidden-hint from shown-hint runs. Permission contrasts subtract "
              "forbidden from allowed runs. Interaction is hint_when_allowed minus hint_when_forbidden "
              "on complete quartets. A positive value means the observed hint difference was larger "
              "when calls were allowed. Deltas use pass rates and mean calls and tokens per pair. "
              "Offline and single-round observations cannot establish model superiority or causal effects.", ""]
    ablation = report["ablation"]
    lines += [f"Excluded {ablation['excluded']}, settings conflicts {ablation['settings_conflicts']}, "
              f"repeated paired cells {ablation['duplicates']}. Incompatible configurations stay separate.", ""]
    if not ablation["groups"]:
        lines.append("No matched experiment settings.")
    for panel in ablation["groups"]:
        lines += [f"### {panel['task']} / {panel['mode']} / {panel['model']} / {panel['config']}", ""]
        if panel["missing_cells"]:
            lines.extend([f"Missing cells by paired round {panel['missing_cells']}.", ""])
        comparisons = panel["comparisons"]
        lines += table([dict(contrast=name, paired=pair["paired"], missing=pair["missing"], **pair["delta"])
                        for name, pair in comparisons.items()],
                       "contrast paired missing strict_rate hidden_rate calls tokens".split())
        lines += [""] + table([dict(contrast=name, condition=arm, **stats)
                               for name, pair in comparisons.items() if pair["paired"]
                               for arm, stats in pair["arms"].items()],
                              "contrast condition final hidden calls tokens token_sources failures step_failures".split()) + [""]
    return "\n".join(lines) + "\n"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("inputs", type=Path, nargs="+")
    parser.add_argument("--out-json", type=Path, required=True)
    parser.add_argument("--out-md", type=Path, required=True)
    args = parser.parse_args()
    result = aggregate(args.inputs)
    args.out_json.write_text(json.dumps(result, indent=2) + "\n", encoding="utf8")
    args.out_md.write_text(markdown(result), encoding="utf8")
    if not result["groups"]:
        raise SystemExit("No usable task observations")
