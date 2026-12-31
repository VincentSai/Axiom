"""Shared labels for current and historical typed-hole observations."""

# (disable_mul_div_floor_hint, forbid_mul_div_floor)
MATRIX = {"baseline": (False, False), "hint_removed": (True, False),
          "call_forbidden": (False, True), "joint_ablation": (True, True)}


def execution_mode(arm):
    if arm in ("rust-monolith", "rust-micro"):
        return "whole_module"
    if arm in ("axiom-hole", "t06-single", "t06-split") or arm in MATRIX:
        return "sequential_holes"
    return "unknown"


def ablation(controls, arm):
    mode = execution_mode(arm)
    if mode == "whole_module":
        return "not_applicable"
    if mode == "unknown" or not isinstance(controls, dict):
        return "unknown"
    hint = controls.get("disable_mul_div_floor_hint")
    forbid = controls.get("forbid_mul_div_floor")
    if type(hint) is not bool or type(forbid) is not bool:
        return "unknown"
    return next(name for name, values in MATRIX.items() if values == (hint, forbid))


def budget_method(mode, maximum):
    if maximum is None:
        return "unlimited"
    if type(maximum) is not int or maximum <= 0:
        return "unknown"
    return {"hard-preflight": "estimated_input_with_output_limit",
            "soft-between-steps": "between_steps"}.get(mode, "unknown")


def interrupted(row, result=None):
    """Preserve the failure class and billed usage when no verdict was available."""
    return (bool(row.get("interrupted")) or row.get("completed") is False
            or row.get("stop_reason") == "infrastructure_error"
            or (result or row.get("failure_category")) in (
                "interrupted", "cancelled", "infrastructure_error", "cli_timeout",
                "cli_error", "toolchain_drift", "context_changed"))


def token_source(row, mock):
    history = row.get("history")
    total = row.get("total_tokens")
    parts = [row[key] for key in ("prompt_tokens", "completion_tokens") if row.get(key) is not None]
    if (type(total) is not int or total < 0 or any(type(n) is not int or n < 0 for n in parts)
            or sum(parts) > total):
        return "unknown"
    if row.get("failure_category") == "usage_unavailable":
        return "unknown"
    if row.get("failure_category") == "api_error" and (
            not isinstance(history, list) or not history or not isinstance(history[-1], dict)
            or history[-1].get("usage_reported") is not True or history[-1].get("failure_kind") != "api_error"):
        return "unknown"
    if type(row.get("steps")) is int and row["steps"] == 0:
        return "no_request" if total == 0 and not history else "unknown"
    if mock is True:
        return "estimate" if row.get("token_source") == "estimate" else "unknown"
    if (mock is not False or row.get("usage_reported") is not True
            or row.get("token_source", "provider") != "provider"):
        return "unknown"
    if history is not None and (not isinstance(history, list) or any(
            not isinstance(h, dict) or "error" in h or h.get("usage_reported", True) is not True
            for h in history)):
        return "unknown"
    return "provider"


def budget_status(row, maximum, tokens):
    if tokens is None:
        return "unknown_usage"
    if maximum is None:
        return "unlimited"
    if type(maximum) is not int or maximum <= 0:
        return "unknown_budget"
    if tokens > maximum:
        return "over_budget"
    if row.get("failure_category") == "preflight_blocked":
        return "preflight_blocked"
    if tokens == maximum:
        return "at_limit"
    if row.get("failure_category") == "token_budget_exhausted":
        return "exhausted"
    return "within_budget"


# Only emit fixed labels. Legacy failure messages can include local paths or diagnostic text.
FAILURES = {
    "provider_refusal", "api_error", "empty_response", "usage_unavailable", "preflight_blocked",
    "token_budget_exhausted", "token_budget_exceeded", "call_budget_exhausted", "extract_holes_missing",
    "rust_compile_error", "rust_compile_failed", "local_test_failed", "hidden_oracle_failed",
    "assemble_failed", "emit_rust_failed", "parse_error", "type_error", "effect_violation",
    "smt_counterexample", "vacuous_contract", "solver_unknown", "solver_skipped", "ablation_forbidden_builtin",
    "axiom_rejected", "axiom_unknown", "axiom_skipped", "axiom_parse_type_or_effect_error",
    "candidate_contains_hole", "unresolved_hole", "insufficient_evidence", "other",
    "cli_timeout", "cli_error", "stalled", "infrastructure_error", "toolchain_drift", "cancelled",
    "replay_exhausted", "incomplete_response", "context_changed", "host_check_incomplete",
}


def axiom_step_failure(step, sub_dto=None):
    """Recover only confirmed submit or auto-heal failures, including legacy CLI statuses."""
    if step.get("proved") is True:
        return None
    dto = sub_dto if isinstance(sub_dto, dict) else step
    status = str(dto.get("status") or step.get("status") or "").upper()
    if status.startswith("CLI_ERROR_"):
        return "cli_timeout" if status == "CLI_ERROR_-1" else "cli_error"
    for kind in (dto.get("error_kind"), step.get("error_kind"), step.get("failure_kind")):
        if isinstance(kind, str) and kind in FAILURES:
            return kind
    if dto.get("counter_example") is not None:
        return "smt_counterexample"
    if str(dto.get("reason", "")).startswith("vacuous contract"):
        return "vacuous_contract"
    return {"REJECTED": "axiom_rejected", "UNKNOWN": "solver_unknown", "SKIPPED": "solver_skipped",
            "PROVISIONAL": "insufficient_evidence"}.get(status, "other")


def result_class(row, hidden):
    if hidden is None:
        return "interrupted"
    category = row.get("failure_category")
    if category in ("provider_refusal", "empty_response", "api_error", "usage_unavailable",
                    "token_budget_exceeded", "preflight_blocked", "call_budget_exhausted"):
        return category
    if row.get("false_positive") is True:
        return "false_positive"
    if hidden:
        return "hidden_only" if row.get("local_pass_final") is False else "hidden_pass"
    history = row.get("history")
    if category in ("axiom_rejected", "axiom_unknown", "axiom_skipped", "axiom_provisional",
                    "axiom_parse_type_or_effect_error"):
        if isinstance(history, list) and history and isinstance(history[-1], dict):
            kind = axiom_step_failure(history[-1])
            if kind and (kind != "other" or history[-1].get("failure_kind") == "other"):
                return kind
        if category == "axiom_provisional":
            return "insufficient_evidence"
    return category if isinstance(category, str) and category in FAILURES else "other_failure"


def observation(row, arm, maximum, mock, hidden, *, legacy_budget_mode=None):
    source = token_source(row, mock)
    tokens = None if source == "unknown" else row["total_tokens"]
    # Older runners also used token_budget_exhausted for prompts blocked before sending.
    if (legacy_budget_mode == "hard-preflight" and row.get("failure_category") == "token_budget_exhausted"
            and tokens is not None and type(maximum) is int and tokens < maximum):
        row = dict(row, failure_category="preflight_blocked")
    return dict(execution_mode=execution_mode(arm),
                token_source=source, tokens=tokens, result_class=result_class(row, hidden),
                budget_status=budget_status(row, maximum, tokens))
