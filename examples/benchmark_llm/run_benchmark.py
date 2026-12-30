#!/usr/bin/env python3
"""Axiom v1.3.0 Real LLM Self-Healing Benchmark Suite Runner.

Stdlib-only cross-platform runner that:
  1. Validates all 15 typed-hole benchmark tasks fail-closed (AX004 / UnresolvedHole)
     and pass strict SMT verification + mutation-based contract strength checks when
     filled with their reference expressions (--validate-suite).
  2. Evaluates a real LLM provider (ollama, openai, anthropic, gemini, openai-compat)
     via `axiom pool solve --strict --json` on isolated temporary copies, computing
     pass@1, healed_pass@k, healing_lift, per-tier stats, latency, and failure breakdown.

Refuses `--engine mock` unless `--dry-run-mock` is explicitly passed, and stamps all
mock dry-run outputs with a prominent non-real-LLM banner.
"""

from __future__ import annotations

import argparse
import datetime
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from collections import Counter
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple

SCRIPT_DIR = Path(__file__).resolve().parent
REPO_ROOT = SCRIPT_DIR.parent.parent
DEFAULT_TASKS_JSON = SCRIPT_DIR / "tasks.json"
REAL_ENGINES = ("ollama", "openai", "anthropic", "gemini", "openai-compat")
DRY_RUN_BANNER = "DRY-RUN ONLY (MOCK ENGINE — NOT A REAL LLM)"


def find_axiom_bin(explicit: Optional[str]) -> Path:
    if explicit:
        path = Path(explicit).expanduser().resolve()
        if not path.is_file():
            raise FileNotFoundError(f"specified --axiom-bin not found: {path}")
        return path

    candidates = [
        REPO_ROOT / "target" / "release" / "axiom.exe",
        REPO_ROOT / "target" / "debug" / "axiom.exe",
        REPO_ROOT / "target" / "release" / "axiom",
        REPO_ROOT / "target" / "debug" / "axiom",
    ]
    for candidate in candidates:
        if candidate.is_file():
            return candidate

    on_path = shutil.which("axiom")
    if on_path:
        return Path(on_path).resolve()

    raise FileNotFoundError(
        "could not locate `axiom` binary (checked target/release, target/debug, and PATH). "
        "Build it with `cargo build -p axiom-cli` or pass --axiom-bin <path>."
    )


def load_suite(tasks_json_path: Path) -> Tuple[Dict[str, Any], List[Dict[str, Any]]]:
    data = json.loads(tasks_json_path.read_text(encoding="utf-8"))
    tasks = data.get("tasks")
    if not isinstance(tasks, list) or not tasks:
        raise ValueError(f"no tasks found in {tasks_json_path}")
    return data, tasks


def run_cmd(cmd: List[str], timeout_secs: Optional[int] = None) -> Tuple[int, str, str, float]:
    start = time.perf_counter()
    try:
        proc = subprocess.run(
            cmd,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=timeout_secs,
            check=False,
        )
        elapsed_ms = (time.perf_counter() - start) * 1000.0
        return proc.returncode, proc.stdout, proc.stderr, elapsed_ms
    except subprocess.TimeoutExpired as exc:
        elapsed_ms = (time.perf_counter() - start) * 1000.0
        stdout = exc.stdout if isinstance(exc.stdout, str) else ""
        stderr = exc.stderr if isinstance(exc.stderr, str) else ""
        return -1, stdout, f"TIMEOUT after {timeout_secs}s\n{stderr}".strip(), elapsed_ms


def parse_json_stdout(stdout: str) -> Optional[Any]:
    text = stdout.strip()
    if not text:
        return None
    try:
        return json.loads(text)
    except json.JSONDecodeError:
        return None


def validate_suite(
    axiom_bin: Path,
    tasks_json_path: Path,
    tasks: List[Dict[str, Any]],
    max_mutants: Optional[int],
) -> int:
    suite_dir = tasks_json_path.parent
    print(f"Validating {len(tasks)} task(s) with: {axiom_bin}")
    print("-" * 88)
    failures: List[Tuple[str, str]] = []
    passed = 0

    for task in tasks:
        task_id = task["id"]
        hole_id = task["hole_id"]
        ref_expr = task["reference_expr"]
        src_path = (suite_dir / task["file"]).resolve()
        if not src_path.is_file():
            failures.append((task_id, f"missing source file: {src_path}"))
            print(f"[FAIL] {task_id:<28} missing source file")
            continue

        # (a) Template must fail-closed with AX004 (UnresolvedHole) under `axiom verify --json`.
        rc_tpl, out_tpl, err_tpl, _ = run_cmd([str(axiom_bin), "verify", str(src_path), "--json"])
        tpl_reports = parse_json_stdout(out_tpl)
        if rc_tpl == 0:
            failures.append((task_id, "template unexpectedly passed `axiom verify --json`"))
            print(f"[FAIL] {task_id:<28} template did not fail closed")
            continue
        if not isinstance(tpl_reports, list):
            failures.append((task_id, f"invalid JSON from template verify: {err_tpl or out_tpl}"))
            print(f"[FAIL] {task_id:<28} invalid JSON on template verify")
            continue

        hole_reports = [
            r
            for r in tpl_reports
            if isinstance(r, dict)
            and r.get("status") == "UnresolvedHole"
            and r.get("hole_id") == hole_id
        ]
        if not hole_reports:
            statuses = [r.get("status") for r in tpl_reports if isinstance(r, dict)]
            failures.append(
                (task_id, f"expected AX004 UnresolvedHole for ?{hole_id}, got statuses={statuses}")
            )
            print(f"[FAIL] {task_id:<28} missing UnresolvedHole for ?{hole_id}")
            continue

        # (b) Isolated temp copy: submit --strict, assemble --strict, verify --strict --check-contract-strength.
        with tempfile.TemporaryDirectory(prefix=f"axiom-bench-val-{task_id}-") as tmpdir:
            tmp_root = Path(tmpdir)
            tmp_src = tmp_root / src_path.name
            shutil.copy2(src_path, tmp_src)
            expr_file = tmp_root / "ref.expr"
            expr_file.write_text(ref_expr, encoding="utf-8")
            db_file = tmp_root / "astdb.json"
            assembled_path = tmp_root / "assembled.ax"

            rc_sub, out_sub, err_sub, _ = run_cmd(
                [
                    str(axiom_bin),
                    "pool",
                    "submit",
                    str(tmp_src),
                    "--hole",
                    hole_id,
                    "--expr",
                    str(expr_file),
                    "--db",
                    str(db_file),
                    "--strict",
                    "--json",
                ]
            )
            sub_dto = parse_json_stdout(out_sub)
            if (
                rc_sub != 0
                or not isinstance(sub_dto, dict)
                or str(sub_dto.get("status", "")).upper() != "ACCEPTED"
                or not sub_dto.get("proved")
            ):
                detail = ""
                if isinstance(sub_dto, dict):
                    detail = f"status={sub_dto.get('status')} reason={sub_dto.get('reason')} ce={sub_dto.get('counter_example')}"
                else:
                    detail = (err_sub or out_sub).strip()
                failures.append((task_id, f"pool submit --strict failed: {detail}"))
                print(f"[FAIL] {task_id:<28} submit --strict failed: {detail}")
                continue

            rc_asm, out_asm, err_asm, _ = run_cmd(
                [
                    str(axiom_bin),
                    "pool",
                    "assemble",
                    str(tmp_src),
                    "--db",
                    str(db_file),
                    "-o",
                    str(assembled_path),
                    "--strict",
                ]
            )
            if rc_asm != 0 or not assembled_path.is_file():
                detail = (err_asm or out_asm).strip()
                failures.append((task_id, f"pool assemble --strict failed: {detail}"))
                print(f"[FAIL] {task_id:<28} assemble --strict failed: {detail}")
                continue

            verify_cmd = [
                str(axiom_bin),
                "verify",
                str(assembled_path),
                "--strict",
                "--check-contract-strength",
                "--fail-on-weak",
                "--json",
            ]
            if max_mutants is not None:
                verify_cmd.extend(["--max-mutants", str(max_mutants)])
            rc_ver, out_ver, err_ver, ver_ms = run_cmd(verify_cmd)
            ver_reports = parse_json_stdout(out_ver)
            if rc_ver != 0 or not isinstance(ver_reports, list):
                detail = (err_ver or out_ver).strip()
                failures.append((task_id, f"verify --strict --check-contract-strength failed: {detail}"))
                print(f"[FAIL] {task_id:<28} verify failed")
                continue

            weak = []
            unproved_contracted = []
            mutant_summary = []
            for r in ver_reports:
                if not isinstance(r, dict):
                    continue
                fn = r.get("function_name") or "module"
                has_contracts = bool(r.get("has_contracts"))
                status = r.get("status")
                if has_contracts and status != "Proved":
                    unproved_contracted.append(f"{fn}={status}")
                fals = r.get("falsification")
                if isinstance(fals, dict):
                    f_status = fals.get("status")
                    if f_status == "WeakContract":
                        weak.append(f"{fn} ({len(fals.get('surviving_mutants') or [])} surviving)")
                    elif has_contracts and f_status == "Strong":
                        mutant_summary.append(
                            f"{fn}:{fals.get('mutants_killed', 0)}/{fals.get('mutants_tested', 0)}"
                        )
                    elif has_contracts:
                        weak.append(f"{fn}={f_status}")

            if unproved_contracted:
                msg = f"contracted functions not Proved: {', '.join(unproved_contracted)}"
                failures.append((task_id, msg))
                print(f"[FAIL] {task_id:<28} {msg}")
                continue
            if weak:
                msg = f"weak/non-strong contracts: {', '.join(weak)}"
                failures.append((task_id, msg))
                print(f"[FAIL] {task_id:<28} {msg}")
                continue

            passed += 1
            mut_str = ", ".join(mutant_summary) if mutant_summary else "no-mutants"
            print(
                f"[PASS] {task_id:<28} T{task['tier']} AX004->Proved Strong ({mut_str}) [{ver_ms:.0f}ms]"
            )

    print("-" * 88)
    print(f"Suite validation summary: {passed}/{len(tasks)} passed, {len(failures)} failed.")
    if failures:
        print("\nFailures:")
        for task_id, reason in failures:
            print(f"  - {task_id}: {reason}")
        return 1
    return 0


def classify_failure(rc: int, outcome: Optional[Dict[str, Any]], stderr: str) -> str:
    if rc == -1:
        return "timeout"
    if isinstance(outcome, dict):
        history = outcome.get("history") or []
        if history:
            last = history[-1]
            status = str(last.get("status") or "Unknown")
            return f"heal_exhausted:{status}"
        return "unsolved_empty_history"
    low = stderr.lower()
    if "api key" in low or "unauthorized" in low or "401" in low:
        return "auth_or_api_key_error"
    if "connect" in low or "refused" in low or "resolve" in low:
        return "network_or_endpoint_error"
    return f"cli_error_exit_{rc}"


def classify_step_failure(step: Dict[str, Any]) -> str:
    explicit = step.get("failure_kind")
    if isinstance(explicit, str) and explicit:
        return explicit

    reason = str(step.get("reason") or "").lower()
    ce = str(step.get("counter_example") or "").lower()
    combined = f"{reason}\n{ce}"

    if "syntax parse error" in combined or "expression syntax parse error" in combined:
        return "parse_error"
    if "type error" in combined:
        return "type_error"
    if "effect violation" in combined:
        return "effect_violation"
    if "unresolved hole" in combined:
        return "unresolved_hole"
    if "vacuous contract" in combined:
        return "vacuous_contract"
    if "solver unknown" in combined:
        return "solver_unknown"
    if "verification skipped" in combined:
        return "solver_skipped"
    if "smt counterexample" in reason or (ce.strip() and not ce.strip().startswith("syntax ")):
        return "smt_counterexample"
    return "other"


def classify_healing_kind(
    history: List[Dict[str, Any]],
    pass_at_1: bool,
    healed: bool,
) -> Optional[str]:
    if not healed or pass_at_1 or len(history) <= 1:
        return None
    prior_kinds = {classify_step_failure(step) for step in history[:-1]}
    has_smt = "smt_counterexample" in prior_kinds
    has_syntax_or_type = bool(
        prior_kinds & {"parse_error", "type_error", "effect_violation", "unresolved_hole"}
    )
    if has_smt and has_syntax_or_type:
        return "mixed"
    if has_smt:
        return "smt_counterexample"
    if has_syntax_or_type:
        return "syntax_or_type"
    return "other"


def compute_metrics(results: List[Dict[str, Any]]) -> Dict[str, Any]:
    total = len(results)
    if total == 0:
        return {
            "total_tasks": 0,
            "pass_at_1_count": 0,
            "pass_at_1_rate": 0.0,
            "healed_pass_at_k_count": 0,
            "healed_pass_at_k_rate": 0.0,
            "healing_lift_count": 0,
            "healing_lift_rate": 0.0,
            "smt_counterexample_healed_count": 0,
            "syntax_or_type_healed_count": 0,
            "mixed_healed_count": 0,
            "other_healed_count": 0,
            "avg_steps": 0.0,
            "avg_latency_ms": 0.0,
            "total_latency_ms": 0.0,
            "per_tier": {},
            "failure_breakdown": {},
        }

    pass_at_1 = sum(1 for r in results if r["pass_at_1"])
    healed = sum(1 for r in results if r["healed_pass_at_k"])
    healing_kinds = Counter()
    for r in results:
        hk = r.get("healing_kind")
        if hk is None:
            hk = classify_healing_kind(
                r.get("history") or [],
                bool(r.get("pass_at_1")),
                bool(r.get("healed_pass_at_k")),
            )
        if hk:
            healing_kinds[hk] += 1
    avg_steps = sum(r["total_steps"] for r in results) / total
    total_latency = sum(r["latency_ms"] for r in results)
    avg_latency = total_latency / total

    per_tier: Dict[str, Dict[str, Any]] = {}
    tiers = sorted({int(r["tier"]) for r in results})
    for tier in tiers:
        tier_rows = [r for r in results if int(r["tier"]) == tier]
        t_total = len(tier_rows)
        t_p1 = sum(1 for r in tier_rows if r["pass_at_1"])
        t_hk = sum(1 for r in tier_rows if r["healed_pass_at_k"])
        per_tier[f"tier_{tier}"] = {
            "total_tasks": t_total,
            "pass_at_1_count": t_p1,
            "pass_at_1_rate": round(t_p1 / t_total, 4),
            "healed_pass_at_k_count": t_hk,
            "healed_pass_at_k_rate": round(t_hk / t_total, 4),
            "healing_lift_count": t_hk - t_p1,
            "healing_lift_rate": round((t_hk - t_p1) / t_total, 4),
            "avg_steps": round(sum(r["total_steps"] for r in tier_rows) / t_total, 3),
            "avg_latency_ms": round(sum(r["latency_ms"] for r in tier_rows) / t_total, 2),
        }

    failures = Counter(r["failure_category"] for r in results if r["failure_category"])
    return {
        "total_tasks": total,
        "pass_at_1_count": pass_at_1,
        "pass_at_1_rate": round(pass_at_1 / total, 4),
        "healed_pass_at_k_count": healed,
        "healed_pass_at_k_rate": round(healed / total, 4),
        "healing_lift_count": healed - pass_at_1,
        "healing_lift_rate": round((healed - pass_at_1) / total, 4),
        "smt_counterexample_healed_count": healing_kinds["smt_counterexample"],
        "syntax_or_type_healed_count": healing_kinds["syntax_or_type"],
        "mixed_healed_count": healing_kinds["mixed"],
        "other_healed_count": healing_kinds["other"],
        "avg_steps": round(avg_steps, 3),
        "avg_latency_ms": round(avg_latency, 2),
        "total_latency_ms": round(total_latency, 2),
        "per_tier": per_tier,
        "failure_breakdown": dict(sorted(failures.items())),
    }


def render_markdown(report: Dict[str, Any]) -> str:
    lines: List[str] = []
    if not report["is_real_llm"]:
        lines.append(f"> **{DRY_RUN_BANNER}**")
        lines.append("")
    lines.append("# Axiom LLM Self-Healing Benchmark Report")
    lines.append("")
    lines.append(f"- **Timestamp (UTC)**: `{report['timestamp_utc']}`")
    lines.append(f"- **Engine**: `{report['engine']}`")
    lines.append(f"- **Model**: `{report['model'] or '(provider default)'}`")
    if report.get("base_url"):
        lines.append(f"- **Base URL**: `{report['base_url']}`")
    lines.append(f"- **Max Steps (`k`)**: `{report['max_steps']}`")
    lines.append(f"- **Strict SMT Proof Gate**: `{report['strict']}`")
    lines.append(f"- **Real LLM Run**: `{report['is_real_llm']}`")
    lines.append("")

    m = report["metrics"]
    lines.append("## Overall Summary")
    lines.append("")
    lines.append("| Metric | Value |")
    lines.append("| :--- | :--- |")
    lines.append(f"| Total Tasks | {m['total_tasks']} |")
    lines.append(f"| `pass@1` | {m['pass_at_1_count']}/{m['total_tasks']} ({m['pass_at_1_rate'] * 100:.1f}%) |")
    lines.append(
        f"| `healed_pass@{report['max_steps']}` | {m['healed_pass_at_k_count']}/{m['total_tasks']} ({m['healed_pass_at_k_rate'] * 100:.1f}%) |"
    )
    lines.append(
        f"| `healing_lift` | +{m['healing_lift_count']} (+{m['healing_lift_rate'] * 100:.1f} pp) |"
    )
    lines.append(
        f"| SMT Counterexample Healed | {m.get('smt_counterexample_healed_count', 0)} |"
    )
    lines.append(
        f"| Syntax/Type Healed | {m.get('syntax_or_type_healed_count', 0)} |"
    )
    if m.get("mixed_healed_count", 0) > 0:
        lines.append(f"| Mixed Healed | {m['mixed_healed_count']} |")
    lines.append(f"| Avg Steps | {m['avg_steps']:.2f} |")
    lines.append(f"| Avg Latency | {m['avg_latency_ms']:.0f} ms |")
    lines.append("")

    lines.append("## Per-Tier Breakdown")
    lines.append("")
    lines.append("| Tier | Tasks | `pass@1` | `healed_pass@k` | `healing_lift` | Avg Steps | Avg Latency |")
    lines.append("| :--- | :---: | :---: | :---: | :---: | :---: | :---: |")
    for tier_key, stats in m["per_tier"].items():
        lines.append(
            f"| {tier_key} | {stats['total_tasks']} | "
            f"{stats['pass_at_1_count']}/{stats['total_tasks']} ({stats['pass_at_1_rate'] * 100:.1f}%) | "
            f"{stats['healed_pass_at_k_count']}/{stats['total_tasks']} ({stats['healed_pass_at_k_rate'] * 100:.1f}%) | "
            f"+{stats['healing_lift_count']} (+{stats['healing_lift_rate'] * 100:.1f} pp) | "
            f"{stats['avg_steps']:.2f} | {stats['avg_latency_ms']:.0f} ms |"
        )
    lines.append("")

    if m["failure_breakdown"]:
        lines.append("## Failure Breakdown")
        lines.append("")
        lines.append("| Category | Count |")
        lines.append("| :--- | :---: |")
        for cat, count in m["failure_breakdown"].items():
            lines.append(f"| `{cat}` | {count} |")
        lines.append("")

    lines.append("## Task Results")
    lines.append("")
    lines.append("| Task | Tier | `pass@1` | `healed` | Steps | Latency (ms) | Outcome |")
    lines.append("| :--- | :---: | :---: | :---: | :---: | :---: | :--- |")
    for r in report["results"]:
        p1 = "yes" if r["pass_at_1"] else "no"
        hk = "yes" if r["healed_pass_at_k"] else "no"
        if r["healed_pass_at_k"]:
            kind = r.get("healing_kind")
            if kind is None:
                kind = classify_healing_kind(r.get("history") or [], bool(r["pass_at_1"]), True)
            note = "PROVED (pass@1)" if r["pass_at_1"] else f"PROVED (healed: {kind or 'other'})"
        else:
            note = r["failure_category"] or "failed"
        lines.append(
            f"| `{r['id']}` | T{r['tier']} | {p1} | {hk} | {r['total_steps']} | {r['latency_ms']:.0f} | {note} |"
        )
    lines.append("")
    return "\n".join(lines)


def run_eval(
    axiom_bin: Path,
    tasks_json_path: Path,
    tasks: List[Dict[str, Any]],
    args: argparse.Namespace,
) -> int:
    engine = args.engine.strip().lower()
    is_mock = engine == "mock"
    if is_mock and not args.dry_run_mock:
        print(
            "ERROR: `--engine mock` is refused by default because mock results are NOT real LLM scores.\n"
            "Pass `--dry-run-mock` only for pipeline plumbing checks, or use a real engine: "
            f"{', '.join(REAL_ENGINES)}.",
            file=sys.stderr,
        )
        return 2
    if not is_mock and engine not in REAL_ENGINES:
        print(
            f"ERROR: unsupported engine `{args.engine}`. Choose from: {', '.join(REAL_ENGINES)} (or mock with --dry-run-mock).",
            file=sys.stderr,
        )
        return 2

    if is_mock:
        print("=" * 88)
        print(f"  {DRY_RUN_BANNER}")
        print("=" * 88)

    suite_dir = tasks_json_path.parent
    results: List[Dict[str, Any]] = []
    # Give subprocess extra cushion beyond per-request HTTP timeout * max_steps.
    subprocess_timeout = max(30, args.timeout_secs * max(1, args.max_steps) + 30)

    for task in tasks:
        task_id = task["id"]
        hole_id = task["hole_id"]
        src_path = (suite_dir / task["file"]).resolve()
        if not src_path.is_file():
            results.append(
                {
                    "id": task_id,
                    "tier": task["tier"],
                    "category": task.get("category"),
                    "hole_id": hole_id,
                    "pass_at_1": False,
                    "healed_pass_at_k": False,
                    "total_steps": 0,
                    "latency_ms": 0.0,
                    "final_solution": None,
                    "failure_category": "missing_source_file",
                    "healing_kind": None,
                    "error": f"missing file: {src_path}",
                    "history": [],
                }
            )
            print(f"[MISS] {task_id:<28} T{task['tier']} missing source file")
            continue

        with tempfile.TemporaryDirectory(prefix=f"axiom-bench-run-{task_id}-") as tmpdir:
            tmp_src = Path(tmpdir) / src_path.name
            shutil.copy2(src_path, tmp_src)

            cmd = [
                str(axiom_bin),
                "pool",
                "solve",
                str(tmp_src),
                "--hole",
                hole_id,
                "--engine",
                engine,
                "--max-steps",
                str(args.max_steps),
                "--timeout-secs",
                str(args.timeout_secs),
                "--strict",
                "--json",
            ]
            if args.model:
                cmd.extend(["--model", args.model])
            if args.base_url:
                cmd.extend(["--base-url", args.base_url])
            if args.api_key_env:
                cmd.extend(["--api-key-env", args.api_key_env])
            if args.temperature is not None:
                cmd.extend(["--temperature", str(args.temperature)])

            rc, stdout, stderr, elapsed_ms = run_cmd(cmd, timeout_secs=subprocess_timeout)
            outcome = parse_json_stdout(stdout)

            if isinstance(outcome, dict):
                history = outcome.get("history") or []
                success = bool(outcome.get("success"))
                total_steps = int(outcome.get("total_steps") or len(history))
                step0 = history[0] if history else {}
                pass_at_1 = (
                    str(step0.get("status", "")).upper() == "ACCEPTED"
                    and bool(step0.get("proved"))
                )
                healed = success
                explicit_hk = outcome.get("healing_kind")
                healing_kind = (
                    explicit_hk
                    if isinstance(explicit_hk, str) and explicit_hk
                    else classify_healing_kind(history, pass_at_1, healed)
                )
                failure_category = None if healed else classify_failure(rc, outcome, stderr)
                final_solution = outcome.get("final_solution")
                error_msg = None if healed else (stderr.strip() or None)
            else:
                history = []
                total_steps = 0
                pass_at_1 = False
                healed = False
                healing_kind = None
                final_solution = None
                failure_category = classify_failure(rc, None, stderr)
                error_msg = (stderr or stdout).strip()[:500] or f"exit code {rc}"

            results.append(
                {
                    "id": task_id,
                    "tier": task["tier"],
                    "category": task.get("category"),
                    "hole_id": hole_id,
                    "pass_at_1": pass_at_1,
                    "healed_pass_at_k": healed,
                    "healing_kind": healing_kind,
                    "total_steps": total_steps,
                    "latency_ms": round(elapsed_ms, 2),
                    "final_solution": final_solution,
                    "failure_category": failure_category,
                    "error": error_msg,
                    "history": history,
                }
            )
            tag = "P@1 " if pass_at_1 else ("HEAL" if healed else "FAIL")
            extra = (
                failure_category
                if not healed
                else (f"PROVED (healed: {healing_kind})" if healing_kind else "PROVED (pass@1)")
            )
            print(
                f"[{tag}] {task_id:<28} T{task['tier']} steps={total_steps}/{args.max_steps} "
                f"{elapsed_ms:7.0f}ms  {extra}"
            )

    metrics = compute_metrics(results)
    report: Dict[str, Any] = {
        "banner": DRY_RUN_BANNER if is_mock else None,
        "is_real_llm": not is_mock,
        "timestamp_utc": datetime.datetime.now(datetime.timezone.utc).isoformat(),
        "suite_name": "axiom-v1.3.0-llm-self-healing-benchmark",
        "axiom_bin": str(axiom_bin),
        "engine": engine,
        "model": args.model,
        "base_url": args.base_url,
        "max_steps": args.max_steps,
        "timeout_secs": args.timeout_secs,
        "strict": True,
        "metrics": metrics,
        "results": results,
    }

    print("-" * 88)
    if is_mock:
        print(f"  {DRY_RUN_BANNER}")
    print(
        f"Summary: pass@1={metrics['pass_at_1_count']}/{metrics['total_tasks']} "
        f"({metrics['pass_at_1_rate'] * 100:.1f}%), "
        f"healed_pass@{args.max_steps}={metrics['healed_pass_at_k_count']}/{metrics['total_tasks']} "
        f"({metrics['healed_pass_at_k_rate'] * 100:.1f}%), "
        f"healing_lift=+{metrics['healing_lift_count']} (+{metrics['healing_lift_rate'] * 100:.1f} pp), "
        f"avg_steps={metrics['avg_steps']:.2f}, avg_latency={metrics['avg_latency_ms']:.0f}ms"
    )

    if args.out_json:
        out_json = Path(args.out_json)
        out_json.parent.mkdir(parents=True, exist_ok=True)
        out_json.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
        print(f"Wrote JSON report: {out_json}")

    if args.out_md:
        out_md = Path(args.out_md)
        out_md.parent.mkdir(parents=True, exist_ok=True)
        out_md.write_text(render_markdown(report), encoding="utf-8")
        print(f"Wrote Markdown report: {out_md}")

    return 0


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Axiom v1.3.0 Real LLM Self-Healing Benchmark Suite Runner"
    )
    parser.add_argument(
        "--axiom-bin",
        default=None,
        help="Path to the axiom CLI binary (defaults to target/release, target/debug, or PATH).",
    )
    parser.add_argument(
        "--tasks-json",
        default=str(DEFAULT_TASKS_JSON),
        help="Path to tasks.json manifest (default: examples/benchmark_llm/tasks.json).",
    )
    parser.add_argument(
        "--validate-suite",
        action="store_true",
        help="Verify every template fails-closed with AX004 and passes strict + contract-strength verification with reference_expr.",
    )
    parser.add_argument(
        "--max-mutants",
        type=int,
        default=None,
        help="Optional --max-mutants forwarded to `axiom verify --check-contract-strength` during --validate-suite.",
    )
    parser.add_argument(
        "--engine",
        default=None,
        help="LLM engine: ollama, openai, anthropic, gemini, openai-compat (or mock with --dry-run-mock).",
    )
    parser.add_argument("--model", default=None, help="Model identifier passed to `axiom pool solve`.")
    parser.add_argument("--base-url", default=None, help="Optional HTTP/HTTPS base URL override.")
    parser.add_argument(
        "--api-key-env",
        default=None,
        help="Optional environment variable name holding the provider API key.",
    )
    parser.add_argument("--temperature", type=float, default=None, help="Optional sampling temperature.")
    parser.add_argument("--max-steps", type=int, default=3, help="Max self-healing steps (default: 3).")
    parser.add_argument("--timeout-secs", type=int, default=60, help="Per-request HTTP timeout in seconds (default: 60).")
    parser.add_argument("--tier", type=int, choices=[1, 2, 3], default=None, help="Filter to a single tier (1, 2, or 3).")
    parser.add_argument("--task", default=None, help="Filter to a single task ID.")
    parser.add_argument("--out-json", default=None, help="Write structured JSON report to this path.")
    parser.add_argument("--out-md", default=None, help="Write Markdown summary report to this path.")
    parser.add_argument(
        "--dry-run-mock",
        action="store_true",
        help="Explicitly allow `--engine mock` for plumbing tests only (output stamped as non-real).",
    )
    return parser


def main(argv: Optional[List[str]] = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)

    if not args.validate_suite and not args.engine:
        parser.error("specify either --validate-suite or --engine <provider>")
    if args.max_steps < 1:
        parser.error("--max-steps must be >= 1")
    if args.timeout_secs < 1:
        parser.error("--timeout-secs must be >= 1")

    tasks_json_path = Path(args.tasks_json).resolve()
    _, tasks = load_suite(tasks_json_path)

    if args.tier is not None:
        tasks = [t for t in tasks if int(t["tier"]) == args.tier]
    if args.task is not None:
        tasks = [t for t in tasks if t["id"] == args.task]
    if not tasks:
        print("ERROR: no benchmark tasks matched the selected filters.", file=sys.stderr)
        return 2

    axiom_bin = find_axiom_bin(args.axiom_bin)

    if args.validate_suite:
        return validate_suite(axiom_bin, tasks_json_path, tasks, args.max_mutants)

    return run_eval(axiom_bin, tasks_json_path, tasks, args)


if __name__ == "__main__":
    raise SystemExit(main())
