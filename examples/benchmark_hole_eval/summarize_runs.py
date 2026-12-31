"""Aggregate offline Axiom reports without copying prompts, errors, or file paths."""
import argparse
from collections import defaultdict
import hashlib
import json
from pathlib import Path
import re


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


def configuration(doc, source):
    keys = ("suite_name", "engine", "model", "budget_mode", "max_steps",
            "max_tokens_budget", "temperature", "timeout_secs", "ablation_controls")
    cfg = {key: doc.get(key) for key in keys + ("protocol", "replay", "schema_version", "base_url")}
    mode = "unclassified"
    if doc.get("is_real_llm") is False or doc.get("engine") == "mock" or doc.get("replay"):
        mode = "mock"
    elif doc.get("is_real_llm") is True:
        mode = "real"
    cfg["mode"] = mode
    if any(k not in doc for k in keys) or mode == "unclassified":
        cfg["isolated"] = source
    return dict(config=digest(cfg), model=label(doc.get("model")), mode=mode,
                engine=label(doc.get("engine")), budget_mode=label(doc.get("budget_mode")),
                max_steps=count(doc.get("max_steps")), max_tokens=count(doc.get("max_tokens_budget")),
                schema=count(doc.get("schema_version")) or 1, protocol=label(doc.get("protocol")))


def sample(row, source, round_id, mode, arm):
    # Reject partial positive rows. An interrupted observation has no measured outcome.
    hidden = row.get("hidden_oracle_passed")
    if (type(hidden) is not bool or row.get("interrupted") or row.get("completed") is False
            or row.get("failure_category") in ("interrupted", "cancelled")
            or (hidden and not arm.startswith("rust-") and row.get("local_pass_final") is not True)):
        hidden = None
    tokens = count(row.get("total_tokens"))
    if row.get("usage_reported") is not True and not (
            mode == "mock" and row.get("token_source") == "estimate"):
        tokens = None
    history = row.get("history")
    if (row.get("failure_category") in ("api_error", "usage_unavailable")
            or isinstance(history, list) and any(isinstance(h, dict) and "error" in h for h in history)):
        tokens = None
    repeats = count(row.get("repeated_errors"))
    errors = None
    if isinstance(history, list) and repeats is not None:
        errors = sum(isinstance(h, dict) and h.get("error_kind") == "parse_error" for h in history)
        if errors < repeats:
            errors = repeats = None
    return dict(source=source, round=round_id, hidden=hidden,
                first=row.get("local_pass_at_1") if type(row.get("local_pass_at_1")) is bool else None,
                final=row.get("local_pass_final") if type(row.get("local_pass_final")) is bool else None,
                budget=row.get("budget_exhausted") is True, calls=count(row.get("steps")),
                tokens=tokens, repeats=repeats, parse_errors=errors,
                switches=count(row.get("strategy_switches")))


def summarize(key, rows):
    def fraction(field):
        values = [r[field] for r in rows if r["hidden"] is not None and r[field] is not None]
        return [sum(values), len(values)]

    def total(field):
        return sum(r[field] for r in rows) if all(r[field] is not None for r in rows) else None

    hidden = fraction("hidden")
    tokens = total("tokens")
    return dict(**key, runs=len(rows), interrupted=len(rows)-hidden[1],
                first=fraction("first"), final=fraction("final"), hidden=hidden,
                repeat=[total("repeats"), total("parse_errors")], switches=total("switches"),
                budget_exhausted=total("budget"), calls=total("calls"), tokens=tokens,
                tokens_per_success=tokens / hidden[0] if hidden[0] and tokens is not None else None,
                rounds=sorted(rows, key=lambda r: (r["round"], r["source"])))


def aggregate(paths):
    groups = defaultdict(list)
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
                group = digest([config, arm, row["id"]])
                identity = (group, digest(stamp))
                if identity in seen:
                    if seen[identity] != digest(row):
                        raise SystemExit("Conflicting observations for the same task, arm and round")
                    duplicates += 1
                    continue
                seen[identity] = digest(row)
                keys[group] = dict(**config, arm=label(arm), task=label(row["id"]))
                groups[group].append(sample(row, source, round_id, config["mode"], arm))
    return dict(duplicates=duplicates, unreadable_or_incomplete=unreadable,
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
             "Rates use completed task runs with known outcomes. Repeat counts consecutive same-site "
             "errors per parse failure within a hole. Zero denominators give no rate.",
             "Cost includes all attempts, including failures and interruptions. Mock tokens are estimates. "
             "A single round cannot establish an advantage.", "",
             f"Duplicates {report['duplicates']}, unreadable or incomplete entries {report['unreadable_or_incomplete']}."]
    for g in report["groups"]:
        lines += ["", f"## {g['task']} / {g['arm']} / {g['mode']} / {g['model']}", "",
                  f"{g['engine']} · {g['budget_mode']} · protocol {g['protocol']} · schema {g['schema']} "
                  f"· config {g['config']} · steps {show(g['max_steps'])} · tokens {show(g['max_tokens'])}", ""]
        lines += table([g], "runs interrupted first final hidden repeat switches budget_exhausted calls tokens tokens_per_success".split())
        lines += [""] + table(g["rounds"], "round source first final hidden budget calls tokens repeats parse_errors switches".split())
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
