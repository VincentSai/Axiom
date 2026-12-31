"""Summarize offline blind traces, keeping candidate proofs and host acceptance separate."""
import argparse
from collections import Counter, defaultdict
from decimal import Decimal
import hashlib
import json
import math
from pathlib import Path
import re

from host import CASES


COMPLETED = {"accepted", "host_rejected", "call_budget_exhausted", "unproved"}
METRICS = ("first_proof", "repair_success", "mean_repairs", "host_acceptance")
EVIDENCE = {"offline_synthesis", "external_agent", "supplied_mistake", "supplied_expression",
            "deterministic_search", "scripted_replay"}
INCOMPLETE = {"interrupted", "infrastructure_error"}
VERDICTS = {
    "candidate": {"ParseError", "TypeError", "UnresolvedHole", "EffectViolation", "ContractViolation"},
    "success": {"proved"},
    "unproved": {"Sampled", "Skipped", "Unknown", "VacuousContract"},
}


def sha256(text):
    return hashlib.sha256(text.encode()).hexdigest()


def require(condition):
    if not condition:
        raise ValueError("invalid evidence")


def is_digest(value):
    return isinstance(value, str) and re.fullmatch("[0-9a-f]{64}", value)


def validate(row, legacy):
    # Whitelist labels that can reach a report. Ignore free-form metadata.
    name, stop, pins = row["case"], row["stop_reason"], row["pins"]
    startup_error = (not legacy and stop == "infrastructure_error" and row["calls"] == 0
                     and pins == {"axiom": None, "solver": None})
    require(name in CASES and set(pins) == {"axiom", "solver"}
            and (startup_error or all(map(is_digest, pins.values()))))
    require(stop in ({"accepted", "unrecorded"} if legacy else COMPLETED | INCOMPLETE | {"not_run"}))
    checks, calls = row["rounds"], row["calls"]
    require(isinstance(checks, list) and type(calls) is int)
    require(len(checks) <= calls <= len(checks) + int(stop in INCOMPLETE))
    if not legacy:
        require(isinstance(row["mode"], str) and row["mode"]
                and (is_digest(row["agent_sha256"]) or startup_error and row["agent_sha256"] is None))
        require(type(row["max_rounds"]) is int and 1 <= row["max_rounds"] <= 16
                and calls <= row["max_rounds"])
    if (checks or "pending_candidate" in row) and not legacy:
        require(is_digest(row["task_sha256"]))
    elif row.get("task_sha256") is not None:
        require(is_digest(row["task_sha256"]))
    tokens, cost = row["total_tokens"], row["cost_usd"]
    require(tokens is None or type(tokens) is int and tokens >= 0)
    require(cost is None or type(cost) in (int, float) and math.isfinite(cost) and cost >= 0)
    for index, attempt in enumerate(checks):
        category = attempt["category"]
        require(attempt["status"] in VERDICTS[category])
        require(category == "candidate" or index == len(checks) - 1)
        require(isinstance(attempt["expression"], str) and attempt["expression"].strip())
        require(is_digest(attempt["source_sha256"]) and isinstance(attempt["failed_obligations"], list))
        if category == "success":
            require(not attempt["failed_obligations"])
    last = checks[-1]["category"] if checks else None
    if "pending_candidate" in row:
        pending = row["pending_candidate"]
        require(not legacy and stop in INCOMPLETE and calls == len(checks) + 1
                and last in (None, "candidate"))
        require(isinstance(pending, dict) and set(pending) == {"expression", "source_sha256"}
                and isinstance(pending["expression"], str) and pending["expression"].strip()
                and is_digest(pending["source_sha256"]))
    if stop in {"accepted", "host_rejected"}:
        require(last == "success")
    elif stop == "call_budget_exhausted":
        require(last == "candidate" and calls == row["max_rounds"])
    elif stop == "unproved":
        require(last == "unproved")
    elif stop == "not_run":
        require(not calls)
    if stop == "accepted":
        host = row["host"]
        require(host["status"] == "accepted" and host["pins"] == pins
                and host["source_sha256"] == checks[-1]["source_sha256"]
                and type(host["cases"]) is int and host["cases"] == CASES[name].tests)
    else:
        require("host" not in row)


def legacy_credit(document):
    """Adapt the original verify-only client. Unrecorded host checks remain unknown."""
    attempts = document["rounds"]
    require(isinstance(attempts, list) and attempts)
    categories = {status: category for category, statuses in VERDICTS.items() for status in statuses}
    mode = document.get("mode")
    if mode == "external_expression":
        mode = "supplied_mistake" if (document.get("starting_condition")
                                      and categories[attempts[0]["status"]] == "candidate") else "supplied_expression"
    elif mode == "offline_search":
        mode = "deterministic_search"
    elif mode != "scripted_replay":
        mode = "unknown"
    return dict(document, case="credit", mode=mode, agent_sha256=None, max_rounds=None,
                rounds=[dict(item, category=categories[item["status"]]) for item in attempts],
                calls=len(attempts), total_tokens=None, cost_usd=None,
                stop_reason="accepted" if "host" in document else "unrecorded")


def ratio(numerator, denominator):
    value = numerator / denominator if denominator else None
    return dict(numerator=numerator, denominator=denominator, value=value)


def usage(rows, key):
    observed = [r[key] for r in rows if r[key] is not None]
    total = sum(observed) if key == "total_tokens" else float(sum(Decimal(str(x)) for x in observed))
    return dict(known=total if observed else None, missing_cases=len(rows) - len(observed))


def metrics(rows):
    first = [r for r in rows if r["checks"]]
    repaired = [r for r in first if r["first"] == "candidate"
                and (r["last"] == "success" or r["stop_reason"] == "call_budget_exhausted")]
    stops = Counter(r["stop_reason"] for r in rows)
    return dict(
        cases=len(rows), stop_reasons=dict(stops),
        calls=sum(r["calls"] for r in rows), total_tokens=usage(rows, "total_tokens"),
        cost_usd=usage(rows, "cost_usd"),
        first_proof=ratio(sum(r["first"] == "success" for r in first), len(first)),
        repair_success=ratio(sum(r["last"] == "success" for r in repaired), len(repaired)),
        mean_repairs=ratio(sum(r["checks"] - 1 for r in repaired), len(repaired)),
        host_acceptance=ratio(stops["accepted"], sum(stops[stop] for stop in COMPLETED)),
    )


def summarize(documents):
    groups = defaultdict(list)
    seen = {}
    for document in documents:
        digest = sha256(json.dumps(document, sort_keys=True, separators=(",", ":"), allow_nan=False))
        legacy = "cases" not in document
        if not legacy:
            require(type(document["schema_version"]) is int and document["schema_version"] == 1)
            require(isinstance(document["run_id"], str) and document["run_id"].strip())
            run = sha256(document["run_id"])
            cases = document["cases"]
            require(isinstance(cases, list) and cases and len({r["case"] for r in cases}) == len(cases))
        else:
            require("run_id" not in document and "schema_version" not in document)
            run = digest
            cases = [legacy_credit(document)]
        if run in seen:
            if seen[run] != digest:
                raise ValueError("conflicting trace")
            continue
        seen[run] = digest
        for row in cases:
            validate(row, legacy)
            mode = row["mode"] if row["mode"] in EVIDENCE else "unknown"
            key = (mode, row["agent_sha256"], row["max_rounds"],
                   row["pins"]["axiom"], row["pins"]["solver"])
            checks = [attempt["category"] for attempt in row["rounds"]]
            groups[key].append(dict(run_sha256=run, case=row["case"], task_sha256=row.get("task_sha256"),
                                    calls=row["calls"], total_tokens=row["total_tokens"], cost_usd=row["cost_usd"],
                                    checks=len(checks), first=checks[0] if checks else None,
                                    last=checks[-1] if checks else None, stop_reason=row["stop_reason"]))
    results = []
    for (mode, agent, limit, axiom, solver), rows in groups.items():
        tasks = defaultdict(list)
        for row in rows:
            tasks[row["case"], row["task_sha256"]].append(row)
        results.append(dict(evidence=mode, agent_sha256=agent, max_rounds=limit,
                            pins=dict(axiom=axiom, solver=solver), summary=metrics(rows),
                            tasks=[dict(case=case, task_sha256=digest, **metrics(items))
                                   for (case, digest), items in tasks.items()],
                            observations=rows))
    return dict(schema_version=1, traces=len(seen), groups=results)


def display(metric, mean):
    value = metric["value"]
    if value is None:
        return "—"
    formatted = f"{value:.2f}" if mean else f"{value:.1%}"
    return f'{formatted} ({metric["numerator"]}/{metric["denominator"]})'


def markdown(report):
    lines = ["# Blind candidate outcomes", "",
             f'{report["traces"]} unique traces. These are recorded outcomes. '
             "Agent programs and offline fixtures alone establish no model performance.", "",
             "First proof includes every observed first verdict. Repair success counts later proofs "
             "after an initial rejection among cases reaching proof or exhausting their budget. "
             "Mean repairs counts further checks in that same sample. Host acceptance includes "
             "completed cases, including unproved outcomes, host rejection and budget exhaustion.", "",
             "A dash means no observations. Usage totals show known amounts and counts of missing cases.", ""]
    for index, group in enumerate(report["groups"], 1):
        agent = (group["agent_sha256"] or "unrecorded")[:12]
        pins = group["pins"]
        lines.extend([f'## {index}. {group["evidence"]}', "",
                      f'Agent {agent} · Budget {group["max_rounds"] or "—"} · '
                      f'Axiom {(pins["axiom"] or "—")[:12]} · Z3 {(pins["solver"] or "—")[:12]}', "",
                      "| Task | First proof | Repair success | Mean repairs | Host acceptance | "
                      "Calls | Tokens | USD | Stops |",
                      "| --- | --- | --- | --- | --- | --- | --- | --- | --- |"])
        for row in [group["summary"], *group["tasks"]]:
            task = row.get("case", "All")
            if row.get("task_sha256"):
                task += " " + row["task_sha256"][:12]
            columns = [display(row[name], name == "mean_repairs") for name in METRICS]
            columns.append(str(row["calls"]))
            for name in ("total_tokens", "cost_usd"):
                amount = row[name]["known"]
                missing = row[name]["missing_cases"]
                columns.append(("—" if amount is None else str(amount)) + (f" ({missing} missing)" if missing else ""))
            stops = ", ".join(f"{k} {v}" for k, v in row["stop_reasons"].items())
            lines.append("| " + " | ".join([task, *columns, stops]) + " |")
        lines.append("")
    return "\n".join(lines)


def unique_keys(pairs):
    obj = dict(pairs)
    require(len(obj) == len(pairs))
    return obj


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("traces", nargs="+", type=Path)
    parser.add_argument("--out-json", required=True, type=Path)
    parser.add_argument("--out-md", required=True, type=Path)
    args = parser.parse_args()
    try:
        documents = (json.loads(path.read_text("utf8"), object_pairs_hook=unique_keys) for path in args.traces)
        report = summarize(documents)
        rendered = json.dumps(report, indent=2, allow_nan=False)
        require(args.out_json.resolve() != args.out_md.resolve())
        require(not args.out_json.exists() and not args.out_md.exists())
    except (OSError, ValueError, TypeError, KeyError, AttributeError, OverflowError, RecursionError):
        parser.error("Expected consistent blind traces and two new output files.")
    with args.out_json.open("x", encoding="utf8") as output:
        output.write(rendered + "\n")
    with args.out_md.open("x", encoding="utf8") as output:
        output.write(markdown(report))


if __name__ == "__main__":
    main()
