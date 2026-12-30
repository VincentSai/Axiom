#!/usr/bin/env python3
"""Offline HoleTask v2 vs v3 prompt and repair_hint comparator (zero LLM API calls).

Compares three deterministic prompt surfaces per benchmark task using the real local
`axiom` CLI (`axiom extract-holes` and `axiom pool submit --json`):
  1. `fullfile_baseline`           : exact full-file prompt used by `run_ab.py` (or full source for llm15)
  2. `holetask_v2_reconstructed` : pre-v3 HoleTask (no `doc_comment`, unpruned non-ghost helpers, pre-mul_div_floor syntax rules)
  3. `holetask_v3_actual`          : actual HoleTask v3 JSON (`doc_comment`, reachable-pruned helpers, v1.3.2 syntax rules)

Also runs an offline `repair_hint` probe via `axiom pool submit --json` against 4 real
LLM mistake traps to compare raw error text against v1.3.2 actionable `repair_hint`s.

Token counts are explicitly heuristic estimates: `ceil(len(text) / 4)`.
"""

from __future__ import annotations

import argparse
import dataclasses
import datetime as dt
import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any

PACK_DIR = Path(__file__).resolve().parent
REPO_ROOT = PACK_DIR.parent.parent
LLM15_DIR = REPO_ROOT / "examples" / "benchmark_llm"
if str(PACK_DIR) not in sys.path:
    sys.path.insert(0, str(PACK_DIR))

import run_ab  # noqa: E402
from validate_pack import locate_axiom_bin  # noqa: E402

OFFLINE_BANNER = "OFFLINE PROMPT COMPARISON ONLY — ZERO LLM API CALLS (EST. TOKENS = ceil(chars / 4))"

SYSTEM_PROMPT_V2 = (
    "You are an expert formal verification coding agent writing pure expressions in the Axiom language.\n"
    "Output ONLY the raw pure Axiom expression to fill the requested hole. "
    "Do NOT wrap with `fn`, do NOT use `return`, do NOT include explanations, markdown code blocks, or extra text."
)

SYNTAX_RULES_V2 = [
    "  - Pure `if cond { a } else { b }` expressions ALWAYS require braces `{ ... }` and an `else` branch (NEVER write `if ... then ...` or `cond ? a : b`).",
    "  - Use `0.0d` suffix for Decimal literals; NEVER mix Decimal with Float, and NEVER mix Decimal with Int in `+`, `-`, `%` (only `*` and `/` allow Decimal/Int scaling).",
    "  - Use `Enum.Variant` dot syntax for constructors and `match` patterns (e.g., `Option.Some(v)`, `Option.None`, `Result.Ok(v)`, `Result.Err(e)`, `Fee.Flat(1.0d)`, `match x { Pat => expr, _ => fallback }`). `match` takes a SINGLE value (NO tuple matching `match (a, b)` — use nested `match`), and NO record destructuring (`match v { Type { a, b } => ... }` is invalid — use dot access `v.a`, `v.b`).",
    "  - Records: construct `Type { field: val }` and immutable update `{ ...rec, field: val }` or `Type { ...rec, field: val }`.",
    "  - Blocks: `{ let a = e; tail }` (no loops, no mutation, no `return`).",
    "  - Lists & quantifiers: `[a, b]`, `len(xs)`, `xs[i]`, `push(xs, v)`, `concat(xs, ys)`, `forall i in start..end { pred }`.",
]

SYNTAX_RULES_V3 = SYNTAX_RULES_V2 + [
    "  - Overflow-safe scaled division: `mul_div_floor(a, b, c)` computes exact `floor(a * b / c)` for `Int` or `Decimal` `a` (with `Int` `b`, `c`, requiring `c > 0`), returning the same type as `a`.",
]

REPAIR_HINT_TRAPS = [
    {
        "label": "if_then_else_syntax",
        "source_file": "examples/benchmark_llm/tasks/01_abs_i64.ax",
        "hole_id": "abs_i64_impl",
        "bad_expr": "if x < 0 then -x else x",
    },
    {
        "label": "rust_match_guard",
        "source_file": "examples/benchmark_llm/tasks/01_abs_i64.ax",
        "hole_id": "abs_i64_impl",
        "bad_expr": "match x { _ if x < 0 => -x, _ => x }",
    },
    {
        "label": "record_destructure_in_match",
        "source_file": "examples/benchmark_llm/tasks/07_account_deposit.ax",
        "hole_id": "account_deposit_impl",
        "bad_expr": "match acc { Account { id, balance } => acc }",
    },
    {
        "label": "decimal_int_mixed_add",
        "source_file": "examples/benchmark_llm/tasks/07_account_deposit.ax",
        "hole_id": "account_deposit_impl",
        "bad_expr": "Account { id: acc.id, balance: acc.balance + 1 }",
    },
]

FN_DECL_RE = re.compile(
    r"(?m)^(?P<ghost>ghost\s+)?fn\s+(?P<name>[A-Za-z_][A-Za-z0-9_]*)\s*\((?P<params>[^)]*)\)\s*->\s*(?P<ret>[^{\n]+?)(?=\s+(?:with|requires|ensures)\b|\s*\{)",
)
CLAUSE_BLOCK_RE = re.compile(r"\b(requires|ensures)\s*\{([^}]*)\}", re.S)


def approx_tokens(chars: int) -> int:
    return (chars + 3) // 4


def pct_delta(new_val: int, old_val: int) -> float:
    if old_val == 0:
        return 0.0
    return round(((new_val - old_val) / old_val) * 100.0, 1)


def parse_unpruned_helpers(source_paths: list[Path], target_fn: str) -> list[dict[str, Any]]:
    """Collect all non-target, non-ghost `fn` declarations across entry + imported files."""
    helpers: list[dict[str, Any]] = []
    seen_names: set[str] = set()
    for path in source_paths:
        text = path.read_text(encoding="utf-8")
        for m in FN_DECL_RE.finditer(text):
            if m.group("ghost"):
                continue
            name = m.group("name")
            if name == target_fn or name in seen_names:
                continue
            seen_names.add(name)
            params = re.sub(r"\s+", " ", m.group("params").strip())
            ret = re.sub(r"\s+", " ", m.group("ret").strip())
            tail_start = m.end()
            brace_idx = text.find("{", tail_start)
            header_slice = text[tail_start:brace_idx] if brace_idx != -1 else ""
            # Collect top-level requires/ensures clauses between header and function body.
            # Advance carefully past each clause block.
            reqs: list[str] = []
            enss: list[str] = []
            cursor = tail_start
            while cursor < len(text):
                ws_m = re.match(r"\s*", text[cursor:])
                cursor += ws_m.end() if ws_m else 0
                if cursor >= len(text):
                    break
                kw_m = re.match(r"(requires|ensures)\s*\{", text[cursor:])
                if kw_m:
                    kw = kw_m.group(1)
                    body_start = cursor + kw_m.end()
                    depth = 1
                    idx = body_start
                    while idx < len(text) and depth > 0:
                        if text[idx] == "{":
                            depth += 1
                        elif text[idx] == "}":
                            depth -= 1
                        idx += 1
                    body = text[body_start : idx - 1]
                    items = [
                        re.sub(r"\s+", " ", part.strip())
                        for part in body.split(",")
                        if part.strip()
                    ]
                    if kw == "requires":
                        reqs.extend(items)
                    else:
                        enss.extend(items)
                    cursor = idx
                    continue
                if text[cursor:].startswith("with"):
                    bracket_end = text.find("]", cursor)
                    if bracket_end != -1:
                        cursor = bracket_end + 1
                        continue
                break
            _ = header_slice
            helpers.append(
                {
                    "name": name,
                    "signature": f"fn {name}({params}) -> {ret}",
                    "requires": reqs,
                    "ensures": enss,
                }
            )
    return helpers


def render_hole_prompt(
    task_json: dict[str, Any],
    *,
    include_doc_comment: bool,
    helpers: list[dict[str, Any]],
    syntax_rules: list[str],
) -> str:
    """Mirror `crates/axiom-agent-pool/src/auto_heal.rs::build_hole_prompt_with_obligations`."""
    lines: list[str] = [
        "You are an expert formal verification coding agent writing pure expressions in the Axiom language.",
        "",
        f"Target Function: {task_json['target_function']}",
        f"Target Hole: ?{task_json['hole_id']}",
        f"Return Type: {task_json['return_type']}",
        f"Allowed Effects: {json.dumps(task_json.get('allowed_effects') or [])}",
    ]
    doc = (task_json.get("doc_comment") or "").strip()
    if include_doc_comment and doc:
        indented = doc.replace("\n", "\n  ")
        lines.extend(["", "Specification / Doc Comment:", f"  {indented}"])

    lines.extend(["", "Parameters:"])
    for param in task_json.get("parameters") or []:
        lines.append(f"  - {param['name']}: {param['type']}")

    type_invs = task_json.get("type_invariants") or []
    if type_invs:
        lines.extend(["", "Type Invariants:"])
        for inv_ctx in type_invs:
            lines.append(f"  {inv_ctx['type_name']}:")
            for inv in inv_ctx.get("invariants") or []:
                lines.append(f"    - {inv}")

    type_defs = task_json.get("type_definitions") or []
    if type_defs:
        lines.extend(["", "Type Definitions:"])
        for td in type_defs:
            lines.append(f"  [{td['kind']}] {td['definition']}")

    eff_sigs = task_json.get("effect_signatures") or []
    if eff_sigs:
        lines.extend(["", "Effect Operations:"])
        for eff in eff_sigs:
            lines.append(f"  effect {eff['effect_name']}:")
            for op in eff.get("operations") or []:
                lines.append(f"    - {op}")

    if helpers:
        lines.extend(["", "Available Pure Helpers:"])
        for h in helpers:
            lines.append(f"  {h['signature']}")
            if h.get("requires"):
                lines.append(f"    requires: {', '.join(h['requires'])}")
            if h.get("ensures"):
                lines.append(f"    ensures: {', '.join(h['ensures'])}")

    ghost_helpers = task_json.get("ghost_helpers") or []
    if ghost_helpers:
        lines.extend(["", "Ghost Helpers (spec-only; do NOT call from runtime body):"])
        for gh in ghost_helpers:
            lines.append(f"  {gh['signature']} {{ {gh['body']} }}")

    local_bindings = task_json.get("local_bindings") or []
    if local_bindings:
        lines.extend(["", "Local Variables in Scope:"])
        for b in local_bindings:
            lines.append(f"  - {b['name']}: {b['type']}")

    lines.extend(["", "Axiom Syntax Rules:"])
    lines.extend(syntax_rules)

    contracts = task_json.get("contracts") or {}
    reqs = contracts.get("requires") or []
    enss = contracts.get("ensures") or []
    lines.extend(["", "Formal Contracts:", "  Requires (Preconditions):"])
    if reqs:
        for req in reqs:
            lines.append(f"    - {req}")
    else:
        lines.append("    - None (free input domain)")
    lines.append("  Ensures (Postconditions):")
    for ens in enss:
        lines.append(f"    - {ens}")

    lines.extend(
        [
            "",
            f"Output ONLY the raw pure Axiom expression to replace ?{task_json['hole_id']}.",
        ]
    )
    return "\n".join(lines)


def run_extract_hole(axiom_bin: Path, entry_path: Path, hole_id: str) -> dict[str, Any]:
    with tempfile.TemporaryDirectory(prefix="axiom-v2v3-extract-") as tmpdir:
        out_dir = Path(tmpdir)
        proc = subprocess.run(
            [str(axiom_bin), "extract-holes", str(entry_path), "--out-dir", str(out_dir)],
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            check=False,
        )
        if proc.returncode != 0:
            raise RuntimeError(
                f"`axiom extract-holes` failed for {entry_path} (exit {proc.returncode}): "
                f"{(proc.stderr or proc.stdout).strip()}"
            )
        hole_json_path = out_dir / f"{hole_id}.json"
        if not hole_json_path.is_file():
            found = sorted(p.name for p in out_dir.glob("*.json"))
            raise RuntimeError(
                f"expected extracted hole `{hole_id}.json` from {entry_path}, found: {found}"
            )
        return json.loads(hole_json_path.read_text(encoding="utf-8"))


@dataclasses.dataclass
class TaskComparison:
    pack: str
    task_id: str
    hole_id: str
    is_multifile: bool
    fullfile_chars: int
    fullfile_approx_tokens: int
    v2_chars: int
    v2_approx_tokens: int
    v3_chars: int
    v3_approx_tokens: int
    v3_vs_fullfile_pct: float
    v3_vs_v2_pct: float
    v2_helper_count: int
    v3_helper_count: int
    helpers_pruned: int
    has_doc_comment: bool
    type_defs_count: int
    invariants_count: int
    ghost_helpers_count: int
    v2_prompt_excerpt: str = ""
    v3_prompt_excerpt: str = ""
    fullfile_prompt_excerpt: str = ""


def _excerpt(text: str, max_lines: int = 34, max_chars: int = 1600) -> str:
    clipped_lines = text.splitlines()[:max_lines]
    joined = "\n".join(clipped_lines)
    if len(joined) > max_chars:
        joined = joined[:max_chars] + "\n..."
    elif len(text.splitlines()) > max_lines:
        joined += "\n..."
    return joined


def evaluate_pack(pack: str, axiom_bin: Path) -> list[TaskComparison]:
    results: list[TaskComparison] = []
    if pack == "ab_v13":
        manifest = json.loads((PACK_DIR / "tasks.json").read_text(encoding="utf-8"))
        for task in manifest["tasks"]:
            entry_path = PACK_DIR / task["axiom_entry"]
            support_paths = [PACK_DIR / sf for sf in task.get("axiom_support_files", [])]
            hole_id = task["axiom_hole_id"]
            full_user = run_ab.build_axiom_user_prompt(task, PACK_DIR)
            full_total = f"{run_ab.AXIOM_SYSTEM_PROMPT}\n\n{full_user}"
            task_json = run_extract_hole(axiom_bin, entry_path, hole_id)
            unpruned = parse_unpruned_helpers([entry_path, *support_paths], task_json["target_function"])
            v3_helpers = list(task_json.get("available_helpers") or [])
            # Ensure v2 reconstruction is always a superset of v3 (in case of aliased lowering names).
            v2_helpers = list(unpruned)
            v2_names = {h["name"] for h in v2_helpers}
            for h in v3_helpers:
                if h["name"] not in v2_names:
                    v2_helpers.append(h)

            v2_user = render_hole_prompt(
                task_json,
                include_doc_comment=False,
                helpers=v2_helpers,
                syntax_rules=SYNTAX_RULES_V2,
            )
            v3_user = render_hole_prompt(
                task_json,
                include_doc_comment=True,
                helpers=v3_helpers,
                syntax_rules=SYNTAX_RULES_V3,
            )
            v2_total = f"{SYSTEM_PROMPT_V2}\n\n{v2_user}"
            v3_total = f"{SYSTEM_PROMPT_V2}\n\n{v3_user}"

            is_excerpt_task = task["id"] == "08_cross_module_escrow"
            results.append(
                TaskComparison(
                    pack=pack,
                    task_id=task["id"],
                    hole_id=hole_id,
                    is_multifile=bool(task.get("is_multifile")),
                    fullfile_chars=len(full_total),
                    fullfile_approx_tokens=approx_tokens(len(full_total)),
                    v2_chars=len(v2_total),
                    v2_approx_tokens=approx_tokens(len(v2_total)),
                    v3_chars=len(v3_total),
                    v3_approx_tokens=approx_tokens(len(v3_total)),
                    v3_vs_fullfile_pct=pct_delta(len(v3_total), len(full_total)),
                    v3_vs_v2_pct=pct_delta(len(v3_total), len(v2_total)),
                    v2_helper_count=len(v2_helpers),
                    v3_helper_count=len(v3_helpers),
                    helpers_pruned=max(0, len(v2_helpers) - len(v3_helpers)),
                    has_doc_comment=bool((task_json.get("doc_comment") or "").strip()),
                    type_defs_count=len(task_json.get("type_definitions") or []),
                    invariants_count=len(task_json.get("type_invariants") or []),
                    ghost_helpers_count=len(task_json.get("ghost_helpers") or []),
                    fullfile_prompt_excerpt=_excerpt(full_user) if is_excerpt_task else "",
                    v2_prompt_excerpt=_excerpt(v2_user) if is_excerpt_task else "",
                    v3_prompt_excerpt=_excerpt(v3_user) if is_excerpt_task else "",
                )
            )
    elif pack == "llm15":
        manifest = json.loads((LLM15_DIR / "tasks.json").read_text(encoding="utf-8"))
        for task in manifest["tasks"]:
            entry_path = LLM15_DIR / task["file"]
            hole_id = task["hole_id"]
            src_text = entry_path.read_text(encoding="utf-8").strip()
            full_user = (
                f"# Task: {task['id']}\n\n"
                f"## Description\n{task.get('description', '').strip()}\n\n"
                f"## Axiom Module `{entry_path.name}`\n```axiom\n{src_text}\n```\n\n"
                f"## Deliverable\nReturn ONLY the pure Axiom expression to replace `?{hole_id}`."
            )
            full_total = f"{run_ab.AXIOM_SYSTEM_PROMPT}\n\n{full_user}"
            task_json = run_extract_hole(axiom_bin, entry_path, hole_id)
            unpruned = parse_unpruned_helpers([entry_path], task_json["target_function"])
            v3_helpers = list(task_json.get("available_helpers") or [])
            v2_helpers = list(unpruned)
            v2_names = {h["name"] for h in v2_helpers}
            for h in v3_helpers:
                if h["name"] not in v2_names:
                    v2_helpers.append(h)

            v2_user = render_hole_prompt(
                task_json,
                include_doc_comment=False,
                helpers=v2_helpers,
                syntax_rules=SYNTAX_RULES_V2,
            )
            v3_user = render_hole_prompt(
                task_json,
                include_doc_comment=True,
                helpers=v3_helpers,
                syntax_rules=SYNTAX_RULES_V3,
            )
            v2_total = f"{SYSTEM_PROMPT_V2}\n\n{v2_user}"
            v3_total = f"{SYSTEM_PROMPT_V2}\n\n{v3_user}"

            results.append(
                TaskComparison(
                    pack=pack,
                    task_id=task["id"],
                    hole_id=hole_id,
                    is_multifile=False,
                    fullfile_chars=len(full_total),
                    fullfile_approx_tokens=approx_tokens(len(full_total)),
                    v2_chars=len(v2_total),
                    v2_approx_tokens=approx_tokens(len(v2_total)),
                    v3_chars=len(v3_total),
                    v3_approx_tokens=approx_tokens(len(v3_total)),
                    v3_vs_fullfile_pct=pct_delta(len(v3_total), len(full_total)),
                    v3_vs_v2_pct=pct_delta(len(v3_total), len(v2_total)),
                    v2_helper_count=len(v2_helpers),
                    v3_helper_count=len(v3_helpers),
                    helpers_pruned=max(0, len(v2_helpers) - len(v3_helpers)),
                    has_doc_comment=bool((task_json.get("doc_comment") or "").strip()),
                    type_defs_count=len(task_json.get("type_definitions") or []),
                    invariants_count=len(task_json.get("type_invariants") or []),
                    ghost_helpers_count=len(task_json.get("ghost_helpers") or []),
                )
            )
    else:
        raise ValueError(f"unsupported pack: {pack}")
    return results


def probe_repair_hints(axiom_bin: Path) -> list[dict[str, Any]]:
    probes: list[dict[str, Any]] = []
    for trap in REPAIR_HINT_TRAPS:
        src_path = REPO_ROOT / trap["source_file"]
        with tempfile.TemporaryDirectory(prefix=f"axiom-hint-probe-{trap['label']}-") as tmpdir:
            tmp_root = Path(tmpdir)
            tmp_src = tmp_root / src_path.name
            shutil.copy2(src_path, tmp_src)
            expr_file = tmp_root / "trap.expr"
            expr_file.write_text(trap["bad_expr"], encoding="utf-8")
            db_file = tmp_root / "astdb.json"
            proc = subprocess.run(
                [
                    str(axiom_bin),
                    "pool",
                    "submit",
                    str(tmp_src),
                    "--hole",
                    trap["hole_id"],
                    "--expr",
                    str(expr_file),
                    "--db",
                    str(db_file),
                    "--strict",
                    "--json",
                ],
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
                check=False,
            )
            payload: dict[str, Any] = {}
            if proc.stdout.strip():
                try:
                    payload = json.loads(proc.stdout.strip())
                except json.JSONDecodeError:
                    payload = {}
            probes.append(
                {
                    "label": trap["label"],
                    "source_file": trap["source_file"],
                    "hole_id": trap["hole_id"],
                    "bad_expr": trap["bad_expr"],
                    "exit_code": proc.returncode,
                    "status": payload.get("status"),
                    "error_kind": payload.get("error_kind"),
                    "reason": payload.get("reason"),
                    "repair_hint": payload.get("repair_hint"),
                }
            )
    return probes


def summarize_pack(rows: list[TaskComparison]) -> dict[str, Any]:
    full_c = sum(r.fullfile_chars for r in rows)
    v2_c = sum(r.v2_chars for r in rows)
    v3_c = sum(r.v3_chars for r in rows)
    v2_h = sum(r.v2_helper_count for r in rows)
    v3_h = sum(r.v3_helper_count for r in rows)
    return {
        "tasks": len(rows),
        "fullfile_chars": full_c,
        "fullfile_approx_tokens": sum(r.fullfile_approx_tokens for r in rows),
        "v2_chars": v2_c,
        "v2_approx_tokens": sum(r.v2_approx_tokens for r in rows),
        "v3_chars": v3_c,
        "v3_approx_tokens": sum(r.v3_approx_tokens for r in rows),
        "v3_vs_fullfile_pct": pct_delta(v3_c, full_c),
        "v3_vs_v2_pct": pct_delta(v3_c, v2_c),
        "v2_helpers": v2_h,
        "v3_helpers": v3_h,
        "helpers_pruned": max(0, v2_h - v3_h),
        "tasks_with_doc_comment": sum(1 for r in rows if r.has_doc_comment),
    }


def render_markdown(report: dict[str, Any]) -> str:
    lines: list[str] = [
        f"> **{OFFLINE_BANNER}**",
        "",
        "# Offline `HoleTask` v2 vs v3 Prompt & `repair_hint` Comparison",
        "",
        f"- **Timestamp (UTC)**: `{report['timestamp_utc']}`",
        f"- **Axiom Binary**: `{report['axiom_bin']}`",
        "- **Network / LLM API Calls**: `0`",
        "- **Token Metric Note**: `~tok` values are heuristic `ceil(chars / 4)` estimates (system + user combined). They are **not** provider-billed token counts and cannot replace a controlled live LLM run for accuracy/pass-rate conclusions.",
        "",
        "## Why This Comparison Exists",
        "",
        "`examples/benchmark_ab_v13/run_ab.py` currently sends the full `.ax` source files (plus `specs/<id>.md`) and patches `?hole` directly before running `axiom verify --strict --json`. It does **not** invoke `axiom extract-holes` (`HoleTask` v3 `doc_comment` extraction and reachable-helper pruning) or `axiom pool submit --json` (structured `error_kind` + single-line `repair_hint`). Simply re-running `run_ab.py` on `v1.3.2` therefore cannot isolate `HoleTask` v3's contribution.",
        "",
        "## Aggregate Summary (System + User Prompt Size)",
        "",
        "| Pack | Tasks | Full-File (`run_ab.py`) | `HoleTask` v2 (reconstructed) | `HoleTask` v3 (actual) | v3 vs Full-File | v3 vs v2 | Helpers (v2 → v3) | Tasks w/ `doc_comment` |",
        "| :--- | :---: | ---: | ---: | ---: | ---: | ---: | :---: | :---: |",
    ]
    for pack_name, summary in report["summaries"].items():
        lines.append(
            f"| `{pack_name}` | {summary['tasks']} | "
            f"{summary['fullfile_chars']:,} ch (~{summary['fullfile_approx_tokens']:,}) | "
            f"{summary['v2_chars']:,} ch (~{summary['v2_approx_tokens']:,}) | "
            f"{summary['v3_chars']:,} ch (~{summary['v3_approx_tokens']:,}) | "
            f"{summary['v3_vs_fullfile_pct']:+.1f}% | {summary['v3_vs_v2_pct']:+.1f}% | "
            f"{summary['v2_helpers']} → {summary['v3_helpers']} (-{summary['helpers_pruned']}) | "
            f"{summary['tasks_with_doc_comment']}/{summary['tasks']} |"
        )

    for pack_name, rows in report["packs"].items():
        lines.extend(
            [
                "",
                f"## Per-Task Breakdown: `{pack_name}`",
                "",
                "| Task | Multi | Full-File (ch / ~tok) | v2 (ch / ~tok) | v3 (ch / ~tok) | v3 vs Full | v3 vs v2 | Helpers (v2→v3) | `doc` |",
                "| :--- | :---: | ---: | ---: | ---: | ---: | ---: | :---: | :---: |",
            ]
        )
        for r in rows:
            multi = "yes" if r["is_multifile"] else "no"
            doc = "yes" if r["has_doc_comment"] else "no"
            lines.append(
                f"| `{r['task_id']}` | {multi} | "
                f"{r['fullfile_chars']:,} / ~{r['fullfile_approx_tokens']:,} | "
                f"{r['v2_chars']:,} / ~{r['v2_approx_tokens']:,} | "
                f"{r['v3_chars']:,} / ~{r['v3_approx_tokens']:,} | "
                f"{r['v3_vs_fullfile_pct']:+.1f}% | {r['v3_vs_v2_pct']:+.1f}% | "
                f"{r['v2_helper_count']}→{r['v3_helper_count']} | {doc} |"
            )

    excerpt_row = None
    for rows in report["packs"].values():
        for r in rows:
            if r["task_id"] == "08_cross_module_escrow" and r.get("v3_prompt_excerpt"):
                excerpt_row = r
                break
    if excerpt_row:
        lines.extend(
            [
                "",
                "## Prompt Excerpt Comparison: `08_cross_module_escrow` (Largest Multi-File Task)",
                "",
                f"Full-file user prompt: **{excerpt_row['fullfile_chars']:,} chars** (incl. system prompt) vs. `HoleTask` v2: **{excerpt_row['v2_chars']:,} chars** vs. `HoleTask` v3: **{excerpt_row['v3_chars']:,} chars** (`{excerpt_row['v3_vs_fullfile_pct']:+.1f}%` vs. full-file, `{excerpt_row['v3_vs_v2_pct']:+.1f}%` vs. v2; helpers `{excerpt_row['v2_helper_count']} → {excerpt_row['v3_helper_count']}`).",
                "",
                "### `HoleTask` v2 (Reconstructed — Unpruned Helpers, No `doc_comment`)",
                "```text",
                excerpt_row["v2_prompt_excerpt"],
                "```",
                "",
                "### `HoleTask` v3 (Actual `axiom extract-holes` Output)",
                "```text",
                excerpt_row["v3_prompt_excerpt"],
                "```",
            ]
        )

    lines.extend(
        [
            "",
            "## Offline `axiom pool submit --json` `repair_hint` Probe",
            "",
            "Executed directly against temporary copies of `examples/benchmark_llm/tasks/*.ax` with zero LLM calls:",
            "",
            "| Trap | Hole | Candidate | `error_kind` | Raw `reason` (v2-style) | v1.3.2 `repair_hint` |",
            "| :--- | :--- | :--- | :--- | :--- | :--- |",
        ]
    )
    for p in report["repair_hint_probes"]:
        raw_reason = str(p.get("reason") or "").replace("\n", " ").replace("|", "\\|")
        hint = str(p.get("repair_hint") or "").replace("\n", " ").replace("|", "\\|")
        bad = str(p["bad_expr"]).replace("|", "\\|")
        lines.append(
            f"| `{p['label']}` | `?{p['hole_id']}` | `{bad}` | `{p.get('error_kind')}` | {raw_reason} | {hint} |"
        )

    lines.extend(
        [
            "",
            "## Recommended Next Decision",
            "",
            "- **Zero-cost finding**: Inspect the `v3 vs v2` column and `repair_hint` probe table above to decide whether a paid live v2 vs v3 A/B run is justified (especially on smaller models prone to syntax/match-guard errors, or repositories with many unrelated helper functions where reachable-helper pruning dominates).",
            "- To measure real `pass@1` / token-billing impact later, wire a separate runner arm using `axiom extract-holes` + `axiom pool submit --json` so `run_ab.py`'s existing baseline results remain directly comparable.",
            "",
        ]
    )
    return "\n".join(lines)


def build_report(pack_arg: str, axiom_bin: Path) -> dict[str, Any]:
    pack_names = ["ab_v13", "llm15"] if pack_arg == "all" else [pack_arg]
    packs: dict[str, list[dict[str, Any]]] = {}
    summaries: dict[str, dict[str, Any]] = {}
    for name in pack_names:
        rows = evaluate_pack(name, axiom_bin)
        packs[name] = [dataclasses.asdict(r) for r in rows]
        summaries[name] = summarize_pack(rows)
    return {
        "banner": OFFLINE_BANNER,
        "timestamp_utc": dt.datetime.now(dt.timezone.utc).isoformat(),
        "axiom_bin": str(axiom_bin),
        "packs": packs,
        "summaries": summaries,
        "repair_hint_probes": probe_repair_hints(axiom_bin),
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Offline HoleTask v2 vs v3 prompt and repair_hint comparator (zero API calls)."
    )
    parser.add_argument(
        "--pack",
        choices=["ab_v13", "llm15", "all"],
        default="ab_v13",
        help="Benchmark task pack(s) to compare (default: ab_v13).",
    )
    parser.add_argument("--axiom-bin", default=None, help="Explicit path to axiom CLI binary.")
    parser.add_argument("--out-md", default=None, help="Optional Markdown report output path.")
    parser.add_argument("--out-json", default=None, help="Optional JSON report output path.")
    parser.add_argument(
        "--write-report",
        action="store_true",
        help="Write default report files under examples/benchmark_ab_v13/.",
    )
    args = parser.parse_args(argv)

    axiom_bin = locate_axiom_bin(args.axiom_bin)
    report = build_report(args.pack, axiom_bin)
    md = render_markdown(report)

    out_md = Path(args.out_md) if args.out_md else (
        PACK_DIR / "OFFLINE_V2_V3_PROMPT_COMPARISON.md" if args.write_report else None
    )
    out_json = Path(args.out_json) if args.out_json else (
        PACK_DIR / "offline_v2_v3_comparison.json" if args.write_report else None
    )

    if out_json:
        out_json.parent.mkdir(parents=True, exist_ok=True)
        out_json.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
        print(f"Wrote JSON: {out_json}")
    if out_md:
        out_md.parent.mkdir(parents=True, exist_ok=True)
        out_md.write_text(md, encoding="utf-8")
        print(f"Wrote Markdown: {out_md}")
    if not out_md and not out_json:
        print(md)
    else:
        for name, s in report["summaries"].items():
            print(
                f"[{name}] tasks={s['tasks']} full={s['fullfile_chars']}ch "
                f"v2={s['v2_chars']}ch v3={s['v3_chars']}ch "
                f"(v3 vs full: {s['v3_vs_fullfile_pct']:+.1f}%, v3 vs v2: {s['v3_vs_v2_pct']:+.1f}%, "
                f"helpers: {s['v2_helpers']}->{s['v3_helpers']})"
            )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
