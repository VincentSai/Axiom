"""Strict CLI evidence shared by the stdlib evaluator and the MCP adapter."""
import math
import re


def unique_object(pairs):
    obj = dict(pairs)
    if len(obj) != len(pairs):
        raise ValueError("duplicate JSON field")
    return obj


def strict_acceptance(code, row):
    """A private pool has no concurrent commits, upgrades or merge events."""
    checked = row.get("obligations_checked")
    return (code == 0 and row.get("status") == "ACCEPTED" and row.get("proved") is True
            and type(checked) is int and checked > 0
            and all(isinstance(row.get(k), str) and row[k].strip() for k in ("solver", "solver_version"))
            and row.get("failed_obligations", []) == [] and row.get("cas_events") == []
            and row.get("upgraded_to_verified") is False
            and all(k in row and row[k] is None for k in ("conflict_report", "reason", "counter_example"))
            and not ({"counter_example_exact", "error_kind", "syntax", "repair_hint"} & row.keys()))


def valid_assignment(item):
    if not isinstance(item, dict):
        return False
    kind, value = item.get("kind"), item.get("value")
    if kind in ("Int", "DecimalMicros"):
        return isinstance(value, str) and re.fullmatch("-?[0-9]+", value)
    if kind == "Real":
        return isinstance(value, str) and bool(value)
    if kind == "Bool":
        return type(value) is bool
    if kind == "Approximate":
        return type(value) in (float, int) and math.isfinite(value)
    return kind == "Unavailable" and "value" not in item


def complete_model(model):
    # A constant expression can have a counterexample with no inputs.
    return isinstance(model, dict) and all(valid_assignment(v) for v in model.values())


def complete_counterexample(row):
    """Only confirmed failures with their own models may enter repair memory."""
    failed = row.get("failed_obligations")
    if (not isinstance(row.get("counter_example"), str) or not complete_model(row.get("counter_example_exact"))
            or not isinstance(failed, list) or not failed):
        return False
    ids = set()
    for obligation in failed:
        if not isinstance(obligation, dict):
            return False
        key = obligation.get("id")
        outcome = obligation.get("outcome")
        if (not isinstance(key, str) or not key or key in ids or not obligation.get("kind")
                or not obligation.get("description") or not isinstance(outcome, dict) or set(outcome) != {"Failed"}):
            return False
        ids.add(key)
        model = outcome["Failed"]
        if (not isinstance(model, dict) or not isinstance(model.get("counter_example"), dict)
                or not complete_model(model.get("counter_example_exact"))):
            return False
    return True
