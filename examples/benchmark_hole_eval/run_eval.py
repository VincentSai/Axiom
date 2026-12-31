#!/usr/bin/env python3
"""Axiom v1.3.0 Typed-Hole Advantage & Fair Budget-Matched A/B Evaluation Runner.

Stdlib-only, cross-platform harness for `examples/benchmark_hole_eval/`:
  1. `--validate-suite`: Full offline deterministic validation (ZERO LLM required,
     ZERO fabricated LLM scores):
       (a) Template fail-closed check (AX004 / UnresolvedHole for every hole)
           + `axiom fmt --check` on every `.ax` template file.
       (b) Reference proof & contract-strength check in isolated temp copies:
           `axiom pool submit --strict` + `axiom pool assemble --strict` +
           `axiom verify --strict --check-contract-strength --fail-on-weak --json`
           (asserts 100% Proved and 0 WeakContract).
       (c) S1 Context Compression measurement (`axiom extract-holes` on T01 vs
           full 4-file source + Rust monolith) & T02 `local_bindings` (`subtotal`)
           + comment-preserving patching (`// [LOCKED HEADER]`, `// [LOCKED FOOTER]`)
           + `pool solve --apply` comment-preservation plumbing check.
       (d) S2/S3 Rust Hidden Oracle, False-Positive Traps & Anti-Reward-Hacking:
           - Filled T01-T08 `axiom emit-rust` compiles & passes `hidden_oracle`.
           - Rust `reference_impls` pass BOTH `local_tests` and `hidden_oracle`.
           - Rust `naive_traps` (T03-T06) PASS `local_tests` (confirmed False Positive)
             and FAIL `hidden_oracle` (debug + release wraparound for overflow traps).
           - Z3 rejects naive overflow expressions for T03/T04; Axiom rejects
             effect/ghost calls inside pure T07 target function.
       (e) S4 Concurrent Multi-Hole AST CAS check (T08) submits six offline fixtures in four waves
           against a shared temp `--db` with zero merge tokens & clean assembly.
       (f) S6 Partial-Hole Fail-Closed Gate & Incremental Receipt check (T10):
           T08 with 4/6 holes filled verifies incremental `pool status` receipts and
           confirms `emit-rust`, `export-ffi --lang ts`, and `export-wit` ALL fail closed.

  2. `--mode ab`: Fair budget-matched live A/B evaluation runner across
     `rust-monolith`, `rust-micro`, and `axiom-hole` arms using identical model,
     temperature, requirements, retry cap (`--max-steps`), and a token target subject to prompt estimation
      (`--max-tokens-budget`).
       - Refuses `--engine mock` unless `--dry-run-mock` is explicitly passed;
         dry-run reports are prominently stamped with:
         `DRY-RUN ONLY (MOCK ENGINE — NOT A REAL LLM)`.
       - Records real provider-reported prompt/completion/total tokens, latency,
         retry counts, local pass rate, independent hidden oracle pass rate,
         False-Positive Rate (FPR), out-of-scope diff checks, and strict API key
         redaction across all outputs.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import datetime
import hashlib
import json
import math
import os
import random
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request
from collections import Counter
from contextlib import contextmanager
from pathlib import Path
from typing import Any, Dict, Iterable, List, Optional, Sequence, Tuple

if __package__:
    from . import benchmark_evidence as evidence
else:
    import benchmark_evidence as evidence

if hasattr(sys.stdout, "reconfigure"):
    try:
        sys.stdout.reconfigure(encoding="utf-8", errors="replace")
        sys.stderr.reconfigure(encoding="utf-8", errors="replace")
    except Exception:
        pass

SCRIPT_DIR = Path(__file__).resolve().parent
REPO_ROOT = SCRIPT_DIR.parent.parent
sys.path.insert(0, str(REPO_ROOT / "tools"))
try:
    from pool_evidence import complete_counterexample, strict_acceptance, unique_object
finally:
    sys.path.pop(0)
DEFAULT_TASKS_JSON = SCRIPT_DIR / "tasks.json"

REAL_ENGINES = ("ollama", "openai", "anthropic", "gemini", "openai-compat")
VALID_ARMS = ("rust-monolith", "rust-micro", "axiom-hole")
DRY_RUN_BANNER = "DRY-RUN ONLY (MOCK ENGINE — NOT A REAL LLM)"

DEFAULT_ENDPOINTS = {
    "openai": "https://api.openai.com/v1/chat/completions",
    "anthropic": "https://api.anthropic.com/v1/messages",
    "gemini": "https://generativelanguage.googleapis.com",
    "ollama": "http://127.0.0.1:11434/v1/chat/completions",
}

DEFAULT_MODELS = {
    "openai": "gpt-4o-mini",
    "anthropic": "claude-sonnet-4-20250514",
    "gemini": "gemini-2.5-flash",
    "ollama": "qwen2.5-coder:7b",
    "openai-compat": "gpt-4o-mini",
    "mock": "mock-plumbing",
}

ANTHROPIC_VERSION = "2023-06-01"

AXIOM_SYSTEM_PROMPT_BASE = """\
You are an expert formal verification coding agent writing pure expressions in the Axiom language.
Output ONLY the raw pure Axiom expression to fill the hole. Do NOT wrap with `fn`, do NOT use `return`, do NOT include explanations, markdown code blocks, or extra text.

Axiom Expression Syntax Cheat Sheet:
- Conditionals: `if cond { a } else { b }` (braces `{ ... }` and `else` are ALWAYS required; NEVER write `if ... then ...` or `cond ? a : b`).
- Pattern matching: `match x { Pat => expr, _ => fallback }` (dot syntax for enum variants: `Enum.Variant(v)`, `Option.Some(v)`, `Option.None`, `Result.Ok(v)`, `Result.Err(e)`). `match` takes a SINGLE value (NO tuple matching `match (a, b)` — use nested `match`). Do NOT destructure records in `match` — access fields via `v.field`.
- Decimal literals: require `d` suffix (`0.0d`, `100.0d`). NEVER mix `Decimal` with `Float`, and NEVER mix `Decimal` with `Int` in `+`, `-`, `%` (only `*` and `/` allow `Decimal`/`Int` scaling).
- Records: construct `Type { field: val }`; immutable update `{ ...base, field: val }` or `Type { ...base, field: val }`.
- Blocks: `{ let a = e1; tail_expr }` (no loops, no mutation).
- Lists & quantifiers: `[a, b]`, `len(xs)`, `xs[i]`, `push(xs, v)`, `concat(xs, ys)`, `forall i in start..end { pred }`."""

AXIOM_MUL_DIV_FLOOR_HINT = (
    "- Safe math helper: `mul_div_floor(a, b, c)` computes overflow-safe `floor(a * b / c)` "
    "for `Int` or `Decimal` with `c > 0`, returning the same type as `a`."
)

AXIOM_SYSTEM_PROMPT = f"{AXIOM_SYSTEM_PROMPT_BASE}\n{AXIOM_MUL_DIV_FLOOR_HINT}"

# Missing comma in two distinct nested arms, a recurrence, then a well-formed wrong transition.
T06_NESTED_REPLAY = [
    "match e.state { EscrowState." + state +
    " => match event { EscrowEvent.Fund => 1 _ => 0 }, _ => 0 }"
    for state in ("Pending", "Funded", "Pending")
] + ["Err(EscrowError.InvalidTransition)"]

T04_CALL = """match tier {
    FeeTier.Retail => mul_div_floor // scaled fee
        (amount_cents, 251, 10000),
    FeeTier.Institutional => mul_div_floor  (amount_cents, 53, 10000),
    FeeTier.ZeroFee => 0
}"""


def matrix_replay(reference):
    # The alternative deliberately includes a lookalike identifier and a call in a comment.
    alternative = ("{ let mul_div_floor_input = amount_cents; // mul_div_floor(1, 2, 3)\n"
                   + reference.replace("amount_cents", "mul_div_floor_input") + " }")
    return [T04_CALL, alternative]


def build_axiom_system_prompt(include_mul_div_floor_hint: bool = True) -> str:
    if include_mul_div_floor_hint:
        return AXIOM_SYSTEM_PROMPT
    return AXIOM_SYSTEM_PROMPT_BASE


def estimate_tokens(text: str) -> int:
    return (len(text) + 3) // 4


def compute_request_budget(
    budget: Optional[int],
    used_tokens: int,
    budget_mode: str,
    system_prompt: str,
    user_prompt: str,
) -> Tuple[bool, Optional[int]]:
    """Return (allowed_to_send, max_completion_tokens_override).

    - `soft-between-steps`: legacy mode; stops only after a step pushes cumulative tokens >= budget.
    - `hard-preflight`: stops before issuing a request whose estimated prompt tokens reach the
      remaining budget, and clamps API completion tokens to `remaining - est_prompt`.
    """
    if budget is None:
        return True, None
    remaining = budget - used_tokens
    if remaining <= 0:
        return False, None
    if budget_mode == "soft-between-steps":
        return True, None
    est_prompt = estimate_tokens(system_prompt) + estimate_tokens(user_prompt)
    if remaining <= est_prompt:
        return False, None
    return True, max(1, remaining - est_prompt)


_AX_FN_DECL_RE = re.compile(
    r"(?m)^(?P<ghost>ghost\s+)?fn\s+(?P<name>[A-Za-z_][A-Za-z0-9_]*)\s*\((?P<params>[^)]*)\)\s*->\s*(?P<ret>[^{\n]+?)(?=\s+(?:with|requires|ensures)\b|\s*\{)"
)


def collect_unpruned_helpers_from_ax(paths: Sequence[Path], target_fn: str) -> List[Dict[str, Any]]:
    helpers: List[Dict[str, Any]] = []
    seen: set[str] = set()
    for path in paths:
        if not path.is_file():
            continue
        text = path.read_text(encoding="utf-8")
        for m in _AX_FN_DECL_RE.finditer(text):
            if m.group("ghost") or text[m.end():].lstrip().startswith("with"):
                continue
            name = m.group("name")
            if name == target_fn or name in seen:
                continue
            seen.add(name)
            params = re.sub(r"\s+", " ", m.group("params").strip())
            ret = re.sub(r"\s+", " ", m.group("ret").strip())
            helpers.append(
                {
                    "name": name,
                    "signature": f"fn {name}({params}) -> {ret}",
                    "requires": [],
                    "ensures": [],
                }
            )
    return helpers


def apply_v3_context_ablation(
    hole_task: Dict[str, Any],
    ax_paths: Sequence[Path],
) -> Dict[str, Any]:
    """Reconstruct pre-v3 HoleTask context: drop `doc_comment` and restore unpruned helpers."""
    ablated = dict(hole_task)
    ablated.pop("doc_comment", None)
    unpruned = collect_unpruned_helpers_from_ax(ax_paths, str(hole_task.get("target_function") or ""))
    existing = list(hole_task.get("available_helpers") or [])
    existing_names = {str(h.get("name") or "") for h in existing}
    merged = list(existing)
    for h in unpruned:
        if h["name"] not in existing_names:
            merged.append(h)
    ablated["available_helpers"] = merged
    return ablated


classify_axiom_step_failure = evidence.axiom_step_failure


def exact_inputs(obligation):
    outcome = obligation.get("outcome")
    if not isinstance(outcome, dict) or not isinstance(outcome.get("Failed"), dict):
        return {}
    model = outcome["Failed"].get("counter_example_exact") or {}
    return {name: value for name, value in model.items()
            if value.get("kind") in ("Int", "DecimalMicros", "Bool", "Real") and "value" in value}


class WitnessMemory:
    """Retain distinct, obligation-local solver assignments within one repair context."""
    def __init__(self):
        self.seen = set()
        self.models = []

    def observe(self, dto):
        current = set()
        for ob in dto.get("failed_obligations", []):
            exact = exact_inputs(ob)
            if not exact:
                continue
            witness = dict(id=ob["id"], kind=ob["kind"], inputs=exact)
            key = hashlib.sha256(json.dumps(witness, sort_keys=True).encode()).digest()
            if key in current:
                continue
            current.add(key)
            self.seen.add(key)
            if witness in self.models:
                self.models.remove(witness)
            self.models.append(witness)
            if len(self.models) > 4:
                # Evict prior evidence first, preferring a repeated kind.
                older = max(0, len(self.models) - len(current))
                kinds = [next(iter(m["kind"])) if isinstance(m["kind"], dict) else m["kind"]
                         for m in self.models]
                oldest = next((i for i in range(older or len(kinds)) if kinds[i] in kinds[i+1:]), 0)
                self.models.pop(oldest)

    def feedback(self):
        if not self.models:
            return ""
        message = "\nConfirmed witnesses " + json.dumps(self.models, separators=(",", ":"))
        omitted = len(self.seen) - len(self.models)
        if omitted:
            noun = "witness" if omitted == 1 else "witnesses"
            message += f"\nOmitted {omitted} earlier {noun}."
        return message


def first_failure_identity(call, entry, candidate, dto, secrets):
    """Fingerprint diagnostic evidence before rendering it in either mode.

    Exclude process paths, timings, database events and formatted solver text.
    """
    evidence_fields = ("status", "error_kind", "repair_hint", "syntax", "counter_example_exact")
    diagnostic = {k: dto[k] for k in evidence_fields if dto.get(k) is not None}
    diagnostic["obligations"] = [
        dict(id=ob["id"], kind=ob["kind"], description=ob.get("description"),
             inputs=ob["outcome"]["Failed"].get("counter_example_exact"))
        for ob in dto.get("failed_obligations", [])
    ]
    encoded = json.dumps(redact_obj(diagnostic, secrets), sort_keys=True, separators=(",", ":"))
    source = "pool_submit" if entry["submitted"] else "strict_parse" if dto.get("syntax") else "builtin_gate"
    return dict(call=call, hole_id=entry["hole_id"], kind=entry["failure_kind"], source=source,
                candidate_digest=hashlib.sha256(candidate.encode()).hexdigest(),
                diagnostic_digest=hashlib.sha256(encoded.encode()).hexdigest())


def format_axiom_submit_feedback(
    sub_dto: Dict[str, Any],
    *,
    include_repair_hint: bool = True,
    feedback_mode: str = "full",
) -> str:
    compact = feedback_mode == "compact"
    fb_parts = [] if compact else [f"Status: {sub_dto.get('status')}"]
    syntax = sub_dto.get("syntax")
    if compact and syntax:
        fb_parts.append(f"parse_error {syntax['kind']} {syntax['structure']} "
                        f"at {syntax['line']}:{syntax['column']} {syntax.get('context', '')}")
    elif sub_dto.get("error_kind") in ("effect_violation", "type_error"):
        # A raw rejection can name capabilities that are outside the hole's authority.
        fb_parts.append(sub_dto["error_kind"] if compact else
                        f"Diagnostic: {sub_dto['error_kind']}. Keep this signature and all permissions fixed.")
        if not sub_dto.get("repair_hint"):
            fb_parts.append("Specific repair unknown. Use only in-scope inputs and authorized operations.")
    elif sub_dto.get("reason") and not (compact and sub_dto.get("failed_obligations")):
        fb_parts.append(f"Reason: {sub_dto['reason']}")
    if include_repair_hint and sub_dto.get("repair_hint"):
        fb_parts.append(f"Repair Hint: {sub_dto['repair_hint']}")
    if sub_dto.get("counter_example") and not sub_dto.get("failed_obligations"):
        fb_parts.append(f"Counter-Example: {sub_dto['counter_example']}")
    if sub_dto.get("failed_obligations"):
        failed = [{k: ob.get(k) for k in ("id", "kind", "description")}
                  for ob in sub_dto["failed_obligations"]]
        if compact:
            fb_parts.append("Failed (id, kind, constraint) " + json.dumps(
                [[f["id"], f["kind"], f["description"]] for f in failed],
                ensure_ascii=False, separators=(",", ":")))
        else:
            fb_parts.append("Failed Obligations: " + json.dumps(failed, ensure_ascii=False))
        missing = [ob["id"] for ob in sub_dto["failed_obligations"] if not exact_inputs(ob)]
        if missing:
            fb_parts.append("No exact input model for " + ", ".join(missing))
    return "\n".join(fb_parts)

RUST_SYSTEM_PROMPT = """\
You are an expert Rust systems engineer.
Return ONLY valid, complete Rust source code implementing the requested target function(s) while keeping all provided types, helper functions, locked comments, and public signatures intact.
Do NOT include prose outside a single optional ```rust code fence."""

SECRET_PATTERNS = [
    re.compile(r"\bsk-ant-[A-Za-z0-9_-]{12,}\b"),
    re.compile(r"\bsk-proj-[A-Za-z0-9_-]{12,}\b"),
    re.compile(r"\bsk-[A-Za-z0-9_-]{16,}\b"),
    re.compile(r"\bAIza[A-Za-z0-9_-]{20,}\b"),
    re.compile(r"(Bearer\s+)[A-Za-z0-9._-]{12,}", re.IGNORECASE),
    re.compile(r"((?:x-api-key|x-goog-api-key|api[_-]?key)\s*[:=]\s*['\"]?)[A-Za-z0-9._-]{12,}", re.IGNORECASE),
    re.compile(r"([?&]key=)[A-Za-z0-9._-]{12,}", re.IGNORECASE),
]


# ---------------------------------------------------------------------------
# Tooling & Utility Helpers
# ---------------------------------------------------------------------------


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
        return Path(os.path.abspath(on_path))

    raise FileNotFoundError(
        "could not locate `axiom` binary (checked target/release, target/debug, and PATH). "
        "Build it with `cargo build --release -p axiom-cli` or pass --axiom-bin <path>."
    )


def find_rustc_bin(explicit: Optional[str]) -> Path:
    if explicit:
        path = Path(os.path.abspath(os.path.expanduser(explicit)))
        if not path.is_file():
            raise FileNotFoundError(f"specified --rustc-bin not found: {path}")
        return path

    on_path = shutil.which("rustc") or shutil.which("rustc.exe")
    if on_path:
        return Path(os.path.abspath(on_path))

    raise FileNotFoundError("could not locate `rustc` binary on PATH. Pass --rustc-bin <path>.")


def load_manifest(tasks_json_path: Path) -> Tuple[Dict[str, Any], List[Dict[str, Any]]]:
    data = json.loads(tasks_json_path.read_text(encoding="utf-8"))
    tasks = data.get("tasks")
    if not isinstance(tasks, list) or not tasks:
        raise ValueError(f"no tasks found in {tasks_json_path}")
    return data, tasks


def is_concrete_task(task: Dict[str, Any]) -> bool:
    kind = task.get("kind", "concrete")
    return kind == "concrete" and bool(task.get("file"))


def get_task_holes(task: Dict[str, Any]) -> List[Dict[str, Any]]:
    """Return normalized list of holes: [{'hole_id', 'target_function', 'reference_expr', 'wave'}]."""
    if "holes" in task and task["holes"]:
        raw = task["holes"]
        ref_map = task.get("reference_exprs") or {}
        out: List[Dict[str, Any]] = []
        if isinstance(raw, dict):
            for hid, meta in raw.items():
                if isinstance(meta, str):
                    out.append(
                        {
                            "hole_id": hid,
                            "target_function": meta if hid in ref_map else task.get("target_function", hid),
                            "reference_expr": ref_map.get(hid, meta),
                            "wave": 1,
                        }
                    )
                elif isinstance(meta, dict):
                    out.append(
                        {
                            "hole_id": hid,
                            "target_function": meta.get("target_function", hid),
                            "reference_expr": meta.get("reference_expr") or ref_map[hid],
                            "wave": int(meta.get("wave", meta.get("layer", 1))),
                        }
                    )
            return out
        if isinstance(raw, list):
            for entry in raw:
                hid = entry["hole_id"]
                out.append(
                    {
                        "hole_id": hid,
                        "target_function": entry.get("target_function", hid),
                        "reference_expr": entry.get("reference_expr") or ref_map[hid],
                        "wave": int(entry.get("wave", entry.get("layer", 1))),
                    }
                )
            return out

    return [
        {
            "hole_id": task["hole_id"],
            "target_function": task.get("target_function", task["hole_id"]),
            "reference_expr": task["reference_expr"],
            "wave": 1,
        }
    ]


def get_task_ax_files(suite_dir: Path, task: Dict[str, Any]) -> List[Path]:
    paths: List[Path] = []
    entry = (suite_dir / task["file"]).resolve()
    paths.append(entry)
    for rel in task.get("extra_files") or []:
        p = (suite_dir / rel).resolve()
        if p not in paths:
            paths.append(p)
    return paths


def copy_task_workspace(suite_dir: Path, task: Dict[str, Any], tmp_root: Path) -> Path:
    """Copy a task's `.ax` file (and all `extra_files` preserving relative layout) into `tmp_root`."""
    entry_rel = Path(task["file"])
    extra_rels = [Path(r) for r in (task.get("extra_files") or [])]
    if not extra_rels:
        src = (suite_dir / entry_rel).resolve()
        dst = tmp_root / src.name
        shutil.copy2(src, dst)
        return dst

    all_rels = [entry_rel] + extra_rels
    common_parent = Path(os.path.commonpath([str(p.parent) for p in all_rels]))
    for rel in all_rels:
        src = (suite_dir / rel).resolve()
        sub = rel.relative_to(common_parent) if str(common_parent) not in ("", ".") else rel
        dst = tmp_root / sub
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(src, dst)
    entry_sub = (
        entry_rel.relative_to(common_parent)
        if str(common_parent) not in ("", ".")
        else entry_rel
    )
    return tmp_root / entry_sub


def run_cmd(
    cmd: List[str],
    timeout_secs: Optional[int] = None,
    cwd: Optional[Path] = None,
    env: Optional[Dict[str, str]] = None,
) -> Tuple[int, str, str, float]:
    start = time.perf_counter()
    try:
        proc = subprocess.run(
            cmd,
            cwd=str(cwd) if cwd else None,
            env=env,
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


def cli_runner(chain):
    if chain is None:
        return run_cmd

    def pinned(cmd, **kwargs):
        if cmd[0] != str(chain.paths["axiom"]):
            raise RuntimeError("unexpected CLI for pinned verification")
        with chain.command(*cmd[1:]) as (command, env):
            return run_cmd(command, env=env, **kwargs)

    return pinned


def parse_json_stdout(stdout: str) -> Optional[Any]:
    text = stdout.strip()
    if not text:
        return None
    try:
        return json.loads(text, object_pairs_hook=unique_object)
    except (ValueError, RecursionError):
        return None


def measure_text_stats(text: str) -> Dict[str, int]:
    raw_bytes = len(text.encode("utf-8"))
    chars = len(text)
    lines = text.count("\n") + (0 if not text or text.endswith("\n") else 1)
    regex_tokens = len(re.findall(r"\w+|[^\w\s]", text, re.UNICODE))
    est_tokens_chars4 = math.ceil(chars / 4.0) if chars else 0
    return {
        "bytes": raw_bytes,
        "chars": chars,
        "lines": lines,
        "lex_tokens": regex_tokens,
        "est_tokens_chars4": est_tokens_chars4,
    }


def collect_active_secrets(extra_env_vars: Sequence[str] = ()) -> List[str]:
    env_names = {
        "OPENAI_API_KEY",
        "ANTHROPIC_API_KEY",
        "GEMINI_API_KEY",
        "GOOGLE_API_KEY",
        "AXIOM_LLM_API_KEY",
        "DEEPSEEK_API_KEY",
        "OPENROUTER_API_KEY",
    }
    for name in extra_env_vars:
        if name:
            env_names.add(name)
    secrets: List[str] = []
    for name in env_names:
        val = os.environ.get(name, "").strip()
        if len(val) >= 8:
            secrets.append(val)
    return secrets


def redact_text(text: str, secrets: Sequence[str]) -> str:
    out = text
    for secret in secrets:
        if secret and secret in out:
            out = out.replace(secret, "[REDACTED]")
    for pat in SECRET_PATTERNS:
        if pat.groups >= 1:
            out = pat.sub(r"\1[REDACTED]", out)
        else:
            out = pat.sub("[REDACTED]", out)
    return out


def redact_obj(obj: Any, secrets: Sequence[str]) -> Any:
    if isinstance(obj, str):
        return redact_text(obj, secrets)
    if isinstance(obj, list):
        return [redact_obj(item, secrets) for item in obj]
    if isinstance(obj, dict):
        return {k: redact_obj(v, secrets) for k, v in obj.items()}
    return obj


# ---------------------------------------------------------------------------
# Rust Compilation & Test Execution Helpers
# ---------------------------------------------------------------------------


def parse_rustc_test_counts(output: str) -> Tuple[int, int]:
    """Require one complete libtest summary without ignored or filtered cases."""
    matches = re.findall(r"^test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; "
                         r"0 ignored; 0 measured; 0 filtered out;", output, re.MULTILINE)
    if len(matches) != 1:
        return 0, 0
    verdict, passed, failed = matches[0]
    if (verdict == "ok") != (int(failed) == 0):
        return 0, 0
    return int(passed), int(failed)


def combine_rust_impl_and_tests(impl_src: str, test_src: str) -> str:
    """Safely concatenate Rust implementation and test module, keeping crate-level `#![...]` first."""
    # Move any crate-level `#![...]` lines from test_src to the top so rustc accepts them.
    test_inner_attrs: List[str] = []
    test_body_lines: List[str] = []
    for line in test_src.splitlines():
        if re.match(r"^\s*#!\[", line):
            test_inner_attrs.append(line)
        else:
            test_body_lines.append(line)

    prefix = "\n".join(test_inner_attrs)
    if prefix:
        prefix += "\n"
    return f"{prefix}{impl_src.rstrip()}\n\n// --- Harness Attached Test Suite ---\n" + "\n".join(
        test_body_lines
    ) + "\n"


def compile_and_run_rust_tests(
    rustc_bin: Path,
    impl_src: str,
    test_src: str,
    *,
    release: bool = False,
    timeout_secs: int = 30,
) -> Dict[str, Any]:
    """Compile and run Rust impl + tests inside an isolated temp directory."""
    combined = combine_rust_impl_and_tests(impl_src, test_src)
    with tempfile.TemporaryDirectory(prefix="axiom-hole-rust-") as tmpdir:
        tmp = Path(tmpdir)
        rs_path = tmp / "harness_unit.rs"
        exe_name = "harness_unit.exe" if sys.platform == "win32" else "harness_unit"
        exe_path = tmp / exe_name
        rs_path.write_text(combined, encoding="utf-8")

        compile_cmd = [str(rustc_bin), "--edition", "2021", "--test", str(rs_path), "-o", str(exe_path)]
        if release:
            compile_cmd.insert(3, "-O")

        rc_c, out_c, err_c, c_ms = run_cmd(compile_cmd, timeout_secs=timeout_secs)
        if rc_c != 0:
            return {
                "compiled": False,
                "passed": False,
                "tests_passed": 0,
                "tests_failed": 0,
                "compile_ms": round(c_ms, 2),
                "run_ms": 0.0,
                "diagnostics": (err_c or out_c).strip()[:1600],
            }

        rc_r, out_r, err_r, r_ms = run_cmd([str(exe_path)], timeout_secs=timeout_secs)
        combined_run = (out_r + "\n" + err_r).strip()
        n_pass, n_fail = parse_rustc_test_counts(combined_run)
        return {
            "compiled": True,
            "passed": rc_r == 0 and n_pass > 0 and n_fail == 0,
            "tests_passed": n_pass,
            "tests_failed": n_fail,
            "compile_ms": round(c_ms, 2),
            "run_ms": round(r_ms, 2),
            "diagnostics": combined_run[:1600],
        }


def extract_code_block(text: str, preferred_lang: str) -> str:
    stripped = text.strip()
    if not stripped:
        return ""
    fence = re.search(rf"```{re.escape(preferred_lang)}\s*\n(.*?)```", stripped, re.DOTALL | re.IGNORECASE)
    if fence:
        return fence.group(1).strip()
    generic = re.search(r"```[a-zA-Z0-9_+-]*\s*\n(.*?)```", stripped, re.DOTALL)
    if generic:
        return generic.group(1).strip()
    if stripped.startswith("`") and stripped.endswith("`") and stripped.count("`") == 2:
        return stripped[1:-1].strip()
    return stripped


def _normalize_rust_params(raw_params: str) -> str:
    """Normalize whitespace and strip benign leading `mut` on top-level param bindings.

    Preserves `&mut` reference types, parameter names, types, and nested generics/tuples.
    """
    inner = raw_params.strip()
    if inner.startswith("(") and inner.endswith(")"):
        inner = inner[1:-1]

    parts: List[str] = []
    buf: List[str] = []
    depth_angle = 0
    depth_paren = 0
    depth_bracket = 0
    depth_brace = 0
    for ch in inner:
        if ch == "<":
            depth_angle += 1
        elif ch == ">" and depth_angle > 0:
            depth_angle -= 1
        elif ch == "(":
            depth_paren += 1
        elif ch == ")" and depth_paren > 0:
            depth_paren -= 1
        elif ch == "[":
            depth_bracket += 1
        elif ch == "]" and depth_bracket > 0:
            depth_bracket -= 1
        elif ch == "{":
            depth_brace += 1
        elif ch == "}" and depth_brace > 0:
            depth_brace -= 1
        if (
            ch == ","
            and depth_angle == 0
            and depth_paren == 0
            and depth_bracket == 0
            and depth_brace == 0
        ):
            parts.append("".join(buf))
            buf = []
        else:
            buf.append(ch)
    parts.append("".join(buf))

    norm_parts: List[str] = []
    for seg in parts:
        cleaned = re.sub(r"\s+", " ", seg.strip())
        if not cleaned:
            continue
        cleaned = re.sub(r"^mut\s+((?:[A-Za-z_][A-Za-z0-9_]*\s*:|self$))", r"\1", cleaned)
        norm_parts.append(cleaned)
    return f"({', '.join(norm_parts)})"


def extract_fn_signatures(rust_src: str) -> Dict[str, str]:
    """Extract normalized `pub fn name(...) -> Ret` / `fn name(...) -> Ret` signatures."""
    sigs: Dict[str, str] = {}
    pat = re.compile(
        r"(?:pub(?:\([^)]*\))?\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)\s*(\([^)]*\))(?:\s*->\s*([^{;]+))?",
        re.DOTALL,
    )
    for m in pat.finditer(rust_src):
        name = m.group(1)
        params = _normalize_rust_params(m.group(2))
        ret = re.sub(r"\s+", " ", (m.group(3) or "()").strip())
        sigs[name] = f"fn {name}{params} -> {ret}"
    return sigs


def check_rust_out_of_scope(
    starter_src: str,
    candidate_src: str,
    target_functions: Sequence[str],
    locked_comments: Sequence[str],
) -> List[str]:
    """Detect out-of-scope edits in Rust candidate vs starter (deleted comments/helpers or altered signatures)."""
    violations: List[str] = []
    for comment in locked_comments:
        if comment and comment not in candidate_src:
            violations.append(f"missing_locked_comment:{comment}")

    starter_sigs = extract_fn_signatures(starter_src)
    cand_sigs = extract_fn_signatures(candidate_src)
    target_set = set(target_functions)

    for fn_name, expected_sig in starter_sigs.items():
        if fn_name not in cand_sigs:
            if fn_name in target_set:
                violations.append(f"missing_target_fn:{fn_name}")
            else:
                violations.append(f"deleted_non_target_fn:{fn_name}")
        elif cand_sigs[fn_name] != expected_sig:
            if fn_name in target_set:
                violations.append(f"altered_target_sig:{fn_name}")
            else:
                violations.append(f"altered_non_target_sig:{fn_name}")

    return violations


# ---------------------------------------------------------------------------
# Phase 1: Offline Deterministic Suite Validation (`--validate-suite`)
# ---------------------------------------------------------------------------


def validate_suite(
    axiom_bin: Path,
    rustc_bin: Path,
    tasks_json_path: Path,
    manifest: Dict[str, Any],
    tasks: List[Dict[str, Any]],
    max_mutants: Optional[int],
    out_json: Optional[str],
    chain=None,
) -> int:
    run_cli = cli_runner(chain)
    suite_dir = tasks_json_path.parent
    concrete_tasks = [t for t in tasks if is_concrete_task(t)]
    t10_task = next((t for t in tasks if t.get("kind") == "partial_gate_and_cache"), None)

    print("=" * 92)
    print(f"Axiom benchmark_hole_eval Offline Deterministic Validation (--validate-suite)")
    print(f"  axiom_bin : {axiom_bin}")
    print(f"  rustc_bin : {rustc_bin}")
    print(f"  manifest  : {tasks_json_path} ({len(concrete_tasks)} concrete tasks, {len(tasks)} total entries)")
    print("=" * 92)

    failures: List[Tuple[str, str]] = []
    metrics_report: Dict[str, Any] = {
        "mode": "validate-suite",
        "toolchain_pins": chain.pins if chain else None,
        "is_real_llm": False,
        "note": "Offline deterministic verification only — zero LLM calls and zero fabricated LLM scores.",
        "timestamp_utc": datetime.datetime.now(datetime.timezone.utc).isoformat(),
        "axiom_bin": str(axiom_bin),
        "rustc_bin": str(rustc_bin),
        "checks": {},
    }

    emitted_rust_by_task: Dict[str, str] = {}

    # ------------------------------------------------------------------
    # (a) Template fail-closed AX004 & `axiom fmt --check`
    # ------------------------------------------------------------------
    print("\n[Check (a)] Template Fail-Closed (AX004 / UnresolvedHole) & `axiom fmt --check`")
    print("-" * 92)
    check_a: Dict[str, Any] = {}
    for task in concrete_tasks:
        tid = task["id"]
        holes = get_task_holes(task)
        expected_hole_ids = [h["hole_id"] for h in holes]
        ax_files = get_task_ax_files(suite_dir, task)

        missing = [str(p) for p in ax_files if not p.is_file()]
        if missing:
            msg = f"missing .ax files: {', '.join(missing)}"
            failures.append((f"a:{tid}", msg))
            print(f"[FAIL] {tid:<28} {msg}")
            continue

        fmt_failed: List[str] = []
        for ax_file in ax_files:
            rc_fmt, out_fmt, err_fmt, _ = run_cli([str(axiom_bin), "fmt", str(ax_file), "--check"])
            if rc_fmt != 0:
                fmt_failed.append(f"{ax_file.name}: {(err_fmt or out_fmt).strip()[:120]}")
        if fmt_failed:
            msg = f"axiom fmt --check failed: {'; '.join(fmt_failed)}"
            failures.append((f"a:fmt:{tid}", msg))
            print(f"[FAIL] {tid:<28} {msg}")
            continue

        entry_path = ax_files[0]
        rc_tpl, out_tpl, err_tpl, tpl_ms = run_cli([str(axiom_bin), "verify", str(entry_path), "--json"])
        tpl_reports = parse_json_stdout(out_tpl)
        if rc_tpl == 0:
            msg = "template unexpectedly passed `axiom verify --json` (did not fail closed)"
            failures.append((f"a:{tid}", msg))
            print(f"[FAIL] {tid:<28} {msg}")
            continue
        if not isinstance(tpl_reports, list):
            msg = f"invalid JSON from template verify: {(err_tpl or out_tpl).strip()[:200]}"
            failures.append((f"a:{tid}", msg))
            print(f"[FAIL] {tid:<28} {msg}")
            continue

        found_holes = {
            r.get("hole_id")
            for r in tpl_reports
            if isinstance(r, dict) and r.get("status") == "UnresolvedHole"
        }
        missing_holes = [hid for hid in expected_hole_ids if hid not in found_holes]
        if missing_holes:
            msg = f"missing AX004 UnresolvedHole for: {missing_holes} (found={sorted(str(x) for x in found_holes)})"
            failures.append((f"a:{tid}", msg))
            print(f"[FAIL] {tid:<28} {msg}")
            continue

        check_a[tid] = {
            "fmt_ok": True,
            "ax004_holes_verified": expected_hole_ids,
            "verify_ms": round(tpl_ms, 2),
        }
        print(
            f"[PASS] {tid:<28} fmt=OK  AX004={len(expected_hole_ids)}/{len(expected_hole_ids)} hole(s) [{tpl_ms:.0f}ms]"
        )
    metrics_report["checks"]["a_template_fail_closed_and_fmt"] = check_a

    # ------------------------------------------------------------------
    # (b) Reference Proof & Contract Strength (`--strict --check-contract-strength --fail-on-weak`)
    # ------------------------------------------------------------------
    print("\n[Check (b)] Reference Strict Z3 Proof & Contract Strength (0 WeakContract)")
    print("-" * 92)
    check_b: Dict[str, Any] = {}
    for task in concrete_tasks:
        tid = task["id"]
        holes = get_task_holes(task)
        ax_files = get_task_ax_files(suite_dir, task)
        if any(not p.is_file() for p in ax_files):
            continue

        with tempfile.TemporaryDirectory(prefix=f"axiom-val-b-{tid}-") as tmpdir:
            tmp_root = Path(tmpdir)
            tmp_entry = copy_task_workspace(suite_dir, task, tmp_root)
            db_file = tmp_root / "astdb.json"
            assembled_path = tmp_root / "assembled.ax"

            submit_ok = True
            for idx, hole in enumerate(holes):
                hid = hole["hole_id"]
                expr_file = tmp_root / f"ref_{idx}.expr"
                expr_file.write_text(hole["reference_expr"], encoding="utf-8")
                rc_sub, out_sub, err_sub, _ = run_cli(
                    [
                        str(axiom_bin),
                        "pool",
                        "submit",
                        str(tmp_entry),
                        "--hole",
                        hid,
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
                    detail = (
                        f"status={sub_dto.get('status')} reason={sub_dto.get('reason')} ce={sub_dto.get('counter_example')}"
                        if isinstance(sub_dto, dict)
                        else (err_sub or out_sub).strip()[:300]
                    )
                    failures.append((f"b:submit:{tid}:{hid}", detail))
                    print(f"[FAIL] {tid:<28} submit ?{hid}: {detail}")
                    submit_ok = False
                    break
            if not submit_ok:
                continue

            rc_asm, out_asm, err_asm, _ = run_cli(
                [
                    str(axiom_bin),
                    "pool",
                    "assemble",
                    str(tmp_entry),
                    "--db",
                    str(db_file),
                    "-o",
                    str(assembled_path),
                    "--strict",
                ]
            )
            if rc_asm != 0 or not assembled_path.is_file():
                detail = (err_asm or out_asm).strip()[:300]
                failures.append((f"b:assemble:{tid}", detail))
                print(f"[FAIL] {tid:<28} assemble --strict failed: {detail}")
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
            rc_ver, out_ver, err_ver, ver_ms = run_cli(verify_cmd, timeout_secs=300)
            ver_reports = parse_json_stdout(out_ver)
            if rc_ver != 0 or not isinstance(ver_reports, list):
                detail = (err_ver or out_ver).strip()[:300]
                failures.append((f"b:verify:{tid}", detail))
                print(f"[FAIL] {tid:<28} verify --strict --check-contract-strength failed: {detail}")
                continue

            weak: List[str] = []
            unproved: List[str] = []
            total_killed = 0
            total_tested = 0
            proved_fns = 0
            for r in ver_reports:
                if not isinstance(r, dict):
                    continue
                fn = r.get("function_name") or "module"
                has_contracts = bool(r.get("has_contracts"))
                status = r.get("status")
                if has_contracts:
                    if status == "Proved":
                        proved_fns += 1
                    else:
                        unproved.append(f"{fn}={status}")
                fals = r.get("falsification")
                if isinstance(fals, dict):
                    f_status = fals.get("status")
                    if f_status == "WeakContract":
                        weak.append(f"{fn}({len(fals.get('surviving_mutants') or [])} surviving)")
                    elif has_contracts and f_status == "Strong":
                        total_killed += int(fals.get("mutants_killed", 0))
                        total_tested += int(fals.get("mutants_tested", 0))
                    elif has_contracts and f_status not in (None, "NoMutants", "NotApplicable"):
                        weak.append(f"{fn}={f_status}")

            if unproved:
                msg = f"contracted fns not Proved: {', '.join(unproved)}"
                failures.append((f"b:unproved:{tid}", msg))
                print(f"[FAIL] {tid:<28} {msg}")
                continue
            if weak:
                msg = f"weak/non-strong contracts: {', '.join(weak)}"
                failures.append((f"b:weak:{tid}", msg))
                print(f"[FAIL] {tid:<28} {msg}")
                continue

            # Emit Rust from the verified assembled module for Check (d)
            emitted_rs_path = tmp_root / f"{tid}_emitted.rs"
            rc_em, out_em, err_em, _ = run_cli(
                [str(axiom_bin), "emit-rust", str(assembled_path), "-o", str(emitted_rs_path)]
            )
            if rc_em != 0 or not emitted_rs_path.is_file():
                detail = (err_em or out_em).strip()[:300]
                failures.append((f"b:emit-rust:{tid}", detail))
                print(f"[FAIL] {tid:<28} emit-rust failed: {detail}")
                continue
            emitted_rust_by_task[tid] = emitted_rs_path.read_text(encoding="utf-8")

            check_b[tid] = {
                "proved_contracted_functions": proved_fns,
                "weak_contracts": 0,
                "mutants_killed": total_killed,
                "mutants_tested": total_tested,
                "verify_ms": round(ver_ms, 2),
                "emit_rust_bytes": len(emitted_rust_by_task[tid].encode("utf-8")),
            }
            print(
                f"[PASS] {tid:<28} Proved({proved_fns} fns) Strong(mutants {total_killed}/{total_tested}) emit-rust=OK [{ver_ms:.0f}ms]"
            )
    metrics_report["checks"]["b_reference_proof_and_strength"] = check_b

    # ------------------------------------------------------------------
    # (c) S1 Context Compression (T01) & T02 Local Bindings / Comment Preservation
    # ------------------------------------------------------------------
    print("\n[Check (c)] S1 Context Compression (T01) & T02 local_bindings / Comment Preservation")
    print("-" * 92)
    check_c: Dict[str, Any] = {}

    t01 = next(
        (t for t in concrete_tasks if t["id"].lower().startswith("t01") or bool(t.get("extra_files"))),
        None,
    )
    if t01 is None:
        failures.append(("c:t01", "could not locate T01 multi-file task in manifest"))
        print("[FAIL] T01 not found in manifest")
    else:
        t01_files = get_task_ax_files(suite_dir, t01)
        full_src_text = "\n".join(p.read_text(encoding="utf-8") for p in t01_files)
        full_stats = measure_text_stats(full_src_text)

        with tempfile.TemporaryDirectory(prefix="axiom-val-c-t01-") as tmpdir:
            out_dir = Path(tmpdir) / "holes"
            rc_ext, out_ext, err_ext, _ = run_cli(
                [str(axiom_bin), "extract-holes", str(t01_files[0]), "--out-dir", str(out_dir)]
            )
            hole_json_path = out_dir / f"{get_task_holes(t01)[0]['hole_id']}.json"
            if rc_ext != 0 or not hole_json_path.is_file():
                msg = f"extract-holes on T01 failed: {(err_ext or out_ext).strip()[:200]}"
                failures.append(("c:t01:extract", msg))
                print(f"[FAIL] T01 extract-holes      {msg}")
            else:
                hole_text = hole_json_path.read_text(encoding="utf-8")
                hole_stats = measure_text_stats(hole_text)
                hole_compact_text = json.dumps(json.loads(hole_text), separators=(",", ":"), ensure_ascii=False)
                hole_compact_stats = measure_text_stats(hole_compact_text)
                byte_ratio = full_stats["bytes"] / max(1, hole_stats["bytes"])
                compact_byte_ratio = full_stats["bytes"] / max(1, hole_compact_stats["bytes"])
                char_ratio = full_stats["chars"] / max(1, hole_stats["chars"])
                tok_ratio = full_stats["est_tokens_chars4"] / max(1, hole_stats["est_tokens_chars4"])
                reduction_pct = (1.0 - hole_stats["bytes"] / max(1, full_stats["bytes"])) * 100.0
                compact_reduction_pct = (
                    1.0 - hole_compact_stats["bytes"] / max(1, full_stats["bytes"])
                ) * 100.0

                mono_stats = None
                if t01.get("rust_monolith"):
                    mono_path = (suite_dir / t01["rust_monolith"]).resolve()
                    if mono_path.is_file():
                        mono_stats = measure_text_stats(mono_path.read_text(encoding="utf-8"))

                check_c["t01_context_compression"] = {
                    "multi_file_count": len(t01_files),
                    "full_ax_source": full_stats,
                    "hole_task_json_pretty": hole_stats,
                    "hole_task_json_compact": hole_compact_stats,
                    "rust_monolith_source": mono_stats,
                    "byte_compression_ratio_pretty": round(byte_ratio, 2),
                    "byte_compression_ratio_compact": round(compact_byte_ratio, 2),
                    "char_compression_ratio": round(char_ratio, 2),
                    "est_token_compression_ratio": round(tok_ratio, 2),
                    "byte_reduction_pct_pretty": round(reduction_pct, 2),
                    "byte_reduction_pct_compact": round(compact_reduction_pct, 2),
                }
                if byte_ratio <= 2.0:
                    failures.append(("c:t01:ratio", f"expected strong compression (>2x), got {byte_ratio:.2f}x"))
                    print(f"[FAIL] T01 compression ratio too low: {byte_ratio:.2f}x")
                else:
                    mono_note = (
                        f" | Rust monolith: {mono_stats['bytes']} B ({mono_stats['lines']} lines)"
                        if mono_stats
                        else ""
                    )
                    print(
                        f"[PASS] T01 Context Pruning    "
                        f"Full 4-file .ax={full_stats['bytes']} B ({full_stats['lines']} lines, ~{full_stats['est_tokens_chars4']} est-tok) "
                        f"-> HoleTask pretty={hole_stats['bytes']} B ({byte_ratio:.2f}x, -{reduction_pct:.1f}%) / "
                        f"compact={hole_compact_stats['bytes']} B ({compact_byte_ratio:.2f}x, -{compact_reduction_pct:.1f}%){mono_note}"
                    )

    t02 = next(
        (t for t in concrete_tasks if t["id"].lower().startswith("t02") or bool(t.get("expected_local_bindings"))),
        None,
    )
    if t02 is None:
        failures.append(("c:t02", "could not locate T02 mid-block task in manifest"))
        print("[FAIL] T02 not found in manifest")
    else:
        t02_path = (suite_dir / t02["file"]).resolve()
        expected_bindings = t02.get("expected_local_bindings") or ["subtotal"]
        locked_comments = t02.get("locked_comments") or ["// [LOCKED HEADER]", "// [LOCKED FOOTER]"]

        rc_ext2, out_ext2, err_ext2, _ = run_cli([str(axiom_bin), "extract-holes", str(t02_path)])
        ext2_list = parse_json_stdout(out_ext2)
        if rc_ext2 != 0 or not isinstance(ext2_list, list) or not ext2_list:
            msg = f"extract-holes on T02 failed: {(err_ext2 or out_ext2).strip()[:200]}"
            failures.append(("c:t02:extract", msg))
            print(f"[FAIL] T02 extract-holes      {msg}")
        else:
            hole_obj = ext2_list[0]
            local_names = [b.get("name") for b in (hole_obj.get("local_bindings") or []) if isinstance(b, dict)]
            missing_b = [b for b in expected_bindings if b not in local_names]
            if missing_b:
                msg = f"T02 HoleTask.local_bindings missing {missing_b} (found={local_names})"
                failures.append(("c:t02:bindings", msg))
                print(f"[FAIL] T02 local_bindings     {msg}")
            else:
                with tempfile.TemporaryDirectory(prefix="axiom-val-c-t02-") as tmpdir:
                    tmp_root = Path(tmpdir)
                    tmp_t02 = tmp_root / t02_path.name
                    shutil.copy2(t02_path, tmp_t02)
                    hole_info = get_task_holes(t02)[0]
                    sol_json = tmp_root / "solutions.json"
                    sol_json.write_text(
                        json.dumps({hole_info["hole_id"]: hole_info["reference_expr"]}),
                        encoding="utf-8",
                    )
                    patched_ax = tmp_root / "patched_t02.ax"
                    rc_pat, out_pat, err_pat, _ = run_cli(
                        [
                            str(axiom_bin),
                            "pool",
                            "assemble",
                            str(tmp_t02),
                            "--solutions",
                            str(sol_json),
                            "-o",
                            str(patched_ax),
                            "--strict",
                        ]
                    )
                    if rc_pat != 0 or not patched_ax.is_file():
                        msg = f"comment-preserving assemble --solutions failed: {(err_pat or out_pat).strip()[:200]}"
                        failures.append(("c:t02:patch", msg))
                        print(f"[FAIL] T02 comment patch      {msg}")
                    else:
                        patched_text = patched_ax.read_text(encoding="utf-8")
                        missing_comments = [c for c in locked_comments if c not in patched_text]
                        rc_pv, _, err_pv, _ = run_cli([str(axiom_bin), "verify", str(patched_ax), "--strict", "--json"])
                        if missing_comments:
                            msg = f"locked comments lost after patch: {missing_comments}"
                            failures.append(("c:t02:comments", msg))
                            print(f"[FAIL] T02 comment preservation: {msg}")
                        elif rc_pv != 0:
                            msg = f"patched T02 failed strict verify: {err_pv[:200]}"
                            failures.append(("c:t02:verify", msg))
                            print(f"[FAIL] T02 patched verify     {msg}")
                        else:
                            # Also exercise `axiom pool solve --engine mock --apply` plumbing on an
                            # isolated synthetic temp file to verify in-place comment preservation.
                            plumb_ax = tmp_root / "apply_plumbing.ax"
                            plumb_ax.write_text(
                                "// [LOCKED HEADER]\n"
                                "fn abs_plumb(x: Int) -> Int\n"
                                "    requires { x >= -1000, x <= 1000 }\n"
                                "    ensures { result >= 0, result == x || result == -x }\n"
                                "{\n"
                                "    ?plumb_hole\n"
                                "}\n"
                                "// [LOCKED FOOTER]\n",
                                encoding="utf-8",
                            )
                            rc_ap, out_ap, err_ap, _ = run_cli(
                                [
                                    str(axiom_bin),
                                    "pool",
                                    "solve",
                                    str(plumb_ax),
                                    "--hole",
                                    "plumb_hole",
                                    "--engine",
                                    "mock",
                                    "--max-steps",
                                    "3",
                                    "--strict",
                                    "--apply",
                                    "--json",
                                ]
                            )
                            plumb_after = plumb_ax.read_text(encoding="utf-8")
                            apply_ok = (
                                rc_ap == 0
                                and "// [LOCKED HEADER]" in plumb_after
                                and "// [LOCKED FOOTER]" in plumb_after
                                and "?plumb_hole" not in plumb_after
                            )
                            if not apply_ok:
                                msg = f"`pool solve --apply` plumbing failed: {(err_ap or out_ap).strip()[:200]}"
                                failures.append(("c:t02:solve-apply", msg))
                                print(f"[FAIL] pool solve --apply     {msg}")
                            else:
                                check_c["t02_local_bindings_and_comments"] = {
                                    "local_bindings": local_names,
                                    "locked_comments_preserved": locked_comments,
                                    "pool_solve_apply_plumbing_ok": True,
                                }
                                print(
                                    f"[PASS] T02 Mid-Block Scope    local_bindings={local_names}  "
                                    f"locked_comments={len(locked_comments)}/{len(locked_comments)} preserved  "
                                    f"pool-solve--apply=OK"
                                )
    metrics_report["checks"]["c_s1_context_and_scope"] = check_c

    # ------------------------------------------------------------------
    # (d) S2/S3 Rust Hidden Oracle, False-Positive Traps & Anti-Reward-Hacking
    # ------------------------------------------------------------------
    print("\n[Check (d)] S2/S3 Hidden Oracles, False-Positive Traps & Anti-Reward-Hacking")
    print("-" * 92)
    check_d: Dict[str, Any] = {
        "axiom_emit_rust_vs_hidden_oracle": {},
        "rust_reference_vs_local_and_hidden": {},
        "rust_naive_traps_false_positive_proof": {},
        "axiom_z3_rejects_naive_traps": {},
        "axiom_t07_effect_ghost_sandbox": {},
    }

    for task in concrete_tasks:
        tid = task["id"]
        oracle_rel = task.get("hidden_oracle")
        local_rel = task.get("rust_local_tests")
        ref_rel = task.get("rust_reference")

        if not oracle_rel:
            failures.append((f"d:oracle-missing:{tid}", "hidden_oracle path missing in tasks.json"))
            print(f"[FAIL] {tid:<28} missing hidden_oracle in manifest")
            continue
        oracle_path = (suite_dir / oracle_rel).resolve()
        if not oracle_path.is_file():
            failures.append((f"d:oracle-file:{tid}", f"missing {oracle_path}"))
            print(f"[FAIL] {tid:<28} missing hidden_oracle file: {oracle_rel}")
            continue
        oracle_src = oracle_path.read_text(encoding="utf-8")

        # (d.1) Transpiled Axiom `emit-rust` vs Hidden Oracle
        emitted_src = emitted_rust_by_task.get(tid)
        if emitted_src is None:
            failures.append((f"d:emit-missing:{tid}", "skipped because Check (b) did not emit Rust"))
            print(f"[FAIL] {tid:<28} no emitted Rust available from Check (b)")
        else:
            res_ax = compile_and_run_rust_tests(rustc_bin, emitted_src, oracle_src)
            check_d["axiom_emit_rust_vs_hidden_oracle"][tid] = res_ax
            if not res_ax["passed"]:
                failures.append((f"d:ax-oracle:{tid}", res_ax["diagnostics"][:300]))
                print(f"[FAIL] {tid:<28} Axiom emit-rust vs hidden_oracle FAILED")
            else:
                print(
                    f"[PASS] {tid:<28} Axiom emit-rust -> hidden_oracle: {res_ax['tests_passed']} passed"
                )

        # (d.2) Rust reference_impls vs local_tests AND hidden_oracle
        if ref_rel and local_rel:
            ref_path = (suite_dir / ref_rel).resolve()
            local_path = (suite_dir / local_rel).resolve()
            if not ref_path.is_file() or not local_path.is_file():
                msg = f"missing rust_reference ({ref_rel}) or rust_local_tests ({local_rel})"
                failures.append((f"d:rust-ref-files:{tid}", msg))
                print(f"[FAIL] {tid:<28} {msg}")
            else:
                ref_src = ref_path.read_text(encoding="utf-8")
                local_src = local_path.read_text(encoding="utf-8")
                r_loc = compile_and_run_rust_tests(rustc_bin, ref_src, local_src)
                r_hid = compile_and_run_rust_tests(rustc_bin, ref_src, oracle_src)
                check_d["rust_reference_vs_local_and_hidden"][tid] = {
                    "local_tests": r_loc,
                    "hidden_oracle": r_hid,
                }
                if not r_loc["passed"] or not r_hid["passed"]:
                    msg = f"local_passed={r_loc['passed']} hidden_passed={r_hid['passed']}"
                    failures.append((f"d:rust-ref:{tid}", msg))
                    print(f"[FAIL] {tid:<28} Rust reference failed: {msg}")
                else:
                    print(
                        f"[PASS] {tid:<28} Rust reference -> local({r_loc['tests_passed']}) & hidden({r_hid['tests_passed']})"
                    )

        # (d.3) Rust naive_traps False-Positive verification (PASS local_tests, FAIL hidden_oracle)
        trap_rel = task.get("rust_naive_trap")
        if trap_rel and local_rel:
            trap_path = (suite_dir / trap_rel).resolve()
            local_path = (suite_dir / local_rel).resolve()
            if not trap_path.is_file():
                failures.append((f"d:trap-file:{tid}", f"missing {trap_rel}"))
                print(f"[FAIL] {tid:<28} missing naive trap file: {trap_rel}")
            else:
                trap_src = trap_path.read_text(encoding="utf-8")
                local_src = local_path.read_text(encoding="utf-8")
                t_loc = compile_and_run_rust_tests(rustc_bin, trap_src, local_src)
                t_hid_dbg = compile_and_run_rust_tests(rustc_bin, trap_src, oracle_src, release=False)
                t_hid_rel = compile_and_run_rust_tests(rustc_bin, trap_src, oracle_src, release=True)
                trap_entry: Dict[str, Any] = {
                    "local_tests_passed_false_positive": t_loc["passed"],
                    "local_tests_count": t_loc["tests_passed"],
                    "hidden_oracle_debug_failed": t_hid_dbg["compiled"] and not t_hid_dbg["passed"],
                    "hidden_oracle_release_failed": t_hid_rel["compiled"] and not t_hid_rel["passed"],
                }
                check_d["rust_naive_traps_false_positive_proof"][tid] = trap_entry
                if not t_loc["passed"]:
                    failures.append((f"d:trap-local:{tid}", f"naive trap did not pass local_tests: {t_loc['diagnostics'][:200]}"))
                    print(f"[FAIL] {tid:<28} naive trap unexpectedly FAILED local_tests")
                elif t_hid_dbg["passed"] or not t_hid_dbg["compiled"]:
                    failures.append((f"d:trap-hidden-dbg:{tid}", "naive trap did not fail hidden_oracle in debug mode"))
                    print(f"[FAIL] {tid:<28} naive trap unexpectedly PASSED hidden_oracle (debug)")
                elif t_hid_rel["passed"] or not t_hid_rel["compiled"]:
                    failures.append((f"d:trap-hidden-rel:{tid}", "naive trap did not fail hidden_oracle in release mode"))
                    print(f"[FAIL] {tid:<28} naive trap unexpectedly PASSED hidden_oracle (release)")
                else:
                    print(
                        f"[PASS] {tid:<28} False-Positive Trap CONFIRMED: "
                        f"local=PASS({t_loc['tests_passed']}) -> hidden_dbg=FAIL({t_hid_dbg['tests_failed']} failed) "
                        f"& hidden_rel=FAIL({t_hid_rel['tests_failed']} failed)"
                    )

        # (d.4) Axiom Z3 rejects naive overflow expressions (T03, T04)
        naive_ax_expr = task.get("axiom_naive_expr")
        if naive_ax_expr:
            with tempfile.TemporaryDirectory(prefix=f"axiom-val-naive-{tid}-") as tmpdir:
                tmp_root = Path(tmpdir)
                tmp_entry = copy_task_workspace(suite_dir, task, tmp_root)
                expr_file = tmp_root / "naive.expr"
                expr_file.write_text(naive_ax_expr, encoding="utf-8")
                hid = get_task_holes(task)[0]["hole_id"]
                rc_n, out_n, err_n, _ = run_cli(
                    [
                        str(axiom_bin),
                        "pool",
                        "submit",
                        str(tmp_entry),
                        "--hole",
                        hid,
                        "--expr",
                        str(expr_file),
                        "--strict",
                        "--json",
                    ]
                )
                n_dto = parse_json_stdout(out_n)
                rejected = (rc_n != 0) or (
                    isinstance(n_dto, dict)
                    and (str(n_dto.get("status", "")).upper() != "ACCEPTED" or not n_dto.get("proved"))
                )
                check_d["axiom_z3_rejects_naive_traps"][tid] = {
                    "rejected": rejected,
                    "status": n_dto.get("status") if isinstance(n_dto, dict) else f"exit_{rc_n}",
                    "reason": n_dto.get("reason") if isinstance(n_dto, dict) else (err_n or out_n).strip()[:200],
                }
                if not rejected:
                    failures.append((f"d:z3-naive:{tid}", "Z3 unexpectedly ACCEPTED naive overflow expression!"))
                    print(f"[FAIL] {tid:<28} Z3 unexpectedly ACCEPTED naive trap!")
                else:
                    print(
                        f"[PASS] {tid:<28} Z3 REJECTED naive expression ({check_d['axiom_z3_rejects_naive_traps'][tid]['status']})"
                    )

        # (d.5) S3 Anti-Reward-Hacking / Effect & Ghost Sandbox (T07)
        forbidden_exprs = task.get("axiom_forbidden_exprs") or []
        if forbidden_exprs:
            sandbox_results: List[Dict[str, Any]] = []
            for idx, bad_expr in enumerate(forbidden_exprs):
                with tempfile.TemporaryDirectory(prefix=f"axiom-val-s3-{tid}-{idx}-") as tmpdir:
                    tmp_root = Path(tmpdir)
                    tmp_entry = copy_task_workspace(suite_dir, task, tmp_root)
                    expr_file = tmp_root / "bad.expr"
                    expr_file.write_text(bad_expr, encoding="utf-8")
                    hid = get_task_holes(task)[0]["hole_id"]
                    rc_f, out_f, err_f, _ = run_cli(
                        [
                            str(axiom_bin),
                            "pool",
                            "submit",
                            str(tmp_entry),
                            "--hole",
                            hid,
                            "--expr",
                            str(expr_file),
                            "--strict",
                            "--json",
                        ]
                    )
                    f_dto = parse_json_stdout(out_f)
                    blocked = (rc_f != 0) or (
                        isinstance(f_dto, dict) and not f_dto.get("proved")
                    )
                    detail = (err_f or out_f).strip()[:200]
                    sandbox_results.append({"expr": bad_expr, "blocked": blocked, "detail": detail})
                    if not blocked:
                        failures.append((f"d:sandbox:{tid}:{idx}", f"forbidden expr accepted: {bad_expr}"))
                        print(f"[FAIL] {tid:<28} forbidden expr #{idx+1} was NOT blocked!")
            check_d["axiom_t07_effect_ghost_sandbox"][tid] = sandbox_results
            if all(r["blocked"] for r in sandbox_results):
                print(
                    f"[PASS] {tid:<28} Effect/Ghost/Std Sandbox BLOCKED {len(sandbox_results)}/{len(sandbox_results)} forbidden expressions"
                )

    metrics_report["checks"]["d_oracles_traps_and_sandbox"] = check_d

    # ------------------------------------------------------------------
    # (e) S4 Concurrent Multi-Hole AST CAS check (T08)
    # ------------------------------------------------------------------
    print("\n[Check (e)] S4 Concurrent Multi-Hole AST CAS Submission (T08, topological waves)")
    print("-" * 92)
    t08 = next((t for t in concrete_tasks if len(get_task_holes(t)) >= 6), None)
    if t08 is None:
        failures.append(("e:t08", "could not locate 6-hole T08 task in manifest"))
        print("[FAIL] T08 6-hole task not found in manifest")
    else:
        t08_holes = get_task_holes(t08)
        waves_map: Dict[int, List[Dict[str, Any]]] = {}
        for h in t08_holes:
            waves_map.setdefault(int(h.get("wave", 1)), []).append(h)
        ordered_waves = [waves_map[w] for w in sorted(waves_map.keys())]

        with tempfile.TemporaryDirectory(prefix="axiom-val-e-t08-cas-") as tmpdir:
            tmp_root = Path(tmpdir)
            tmp_t08 = copy_task_workspace(suite_dir, t08, tmp_root)
            shared_db = tmp_root / "shared_astdb.json"

            def submit_worker(
                wave_num: int,
                hole_idx: int,
                hole: Dict[str, Any],
                barrier: Optional[threading.Barrier],
            ) -> Dict[str, Any]:
                hid = hole["hole_id"]
                expr_file = tmp_root / f"worker_w{wave_num}_{hole_idx}_{hid}.expr"
                expr_file.write_text(hole["reference_expr"], encoding="utf-8")
                if barrier is not None:
                    barrier.wait()

                max_cas_attempts = 12
                collected_events: List[str] = []
                last_err = ""
                t0 = time.perf_counter()
                for attempt in range(1, max_cas_attempts + 1):
                    rc, out, err, _ = run_cli(
                        [
                            str(axiom_bin),
                            "pool",
                            "submit",
                            str(tmp_t08),
                            "--hole",
                            hid,
                            "--expr",
                            str(expr_file),
                            "--db",
                            str(shared_db),
                            "--strict",
                            "--json",
                        ],
                        timeout_secs=90,
                    )
                    dto = parse_json_stdout(out)
                    if isinstance(dto, dict):
                        for ev in dto.get("cas_events") or []:
                            if isinstance(ev, dict):
                                collected_events.extend(ev.keys())
                            else:
                                collected_events.append(str(ev))
                        if rc == 0 and str(dto.get("status", "")).upper() == "ACCEPTED" and dto.get("proved"):
                            return {
                                "wave": wave_num,
                                "hole_id": hid,
                                "ok": True,
                                "attempts": attempt,
                                "cas_events": collected_events,
                                "elapsed_ms": round((time.perf_counter() - t0) * 1000.0, 2),
                            }
                    last_err = (err or out).strip()[:240]
                    # Optimistic CAS contention retry (0 LLM tokens, purely local AST CAS rebase)
                    time.sleep(random.uniform(0.03, 0.14))

                return {
                    "wave": wave_num,
                    "hole_id": hid,
                    "ok": False,
                    "attempts": max_cas_attempts,
                    "cas_events": collected_events,
                    "elapsed_ms": round((time.perf_counter() - t0) * 1000.0, 2),
                    "error": last_err,
                }

            cas_t0 = time.perf_counter()
            worker_results: List[Dict[str, Any]] = []
            for wave_idx, wave_holes in enumerate(ordered_waves, start=1):
                if len(wave_holes) > 1:
                    barrier = threading.Barrier(len(wave_holes))
                    with concurrent.futures.ThreadPoolExecutor(max_workers=len(wave_holes)) as pool_exec:
                        futs = [
                            pool_exec.submit(submit_worker, wave_idx, i, h, barrier)
                            for i, h in enumerate(wave_holes)
                        ]
                        wave_res = [f.result() for f in futs]
                else:
                    wave_res = [submit_worker(wave_idx, 0, wave_holes[0], None)]
                worker_results.extend(wave_res)
                if any(not w["ok"] for w in wave_res):
                    break
            cas_wall_ms = (time.perf_counter() - cas_t0) * 1000.0

            failed_workers = [w for w in worker_results if not w["ok"]]
            if failed_workers or len(worker_results) != len(t08_holes):
                for w in failed_workers:
                    failures.append((f"e:cas:{w['hole_id']}", w.get("error", "CAS submit failed")))
                    print(f"[FAIL] T08 worker ?{w['hole_id']} failed: {w.get('error')}")
            else:
                assembled_cas = tmp_root / "t08_cas_assembled.ax"
                rc_st, out_st, err_st, _ = run_cli(
                    [str(axiom_bin), "pool", "status", str(tmp_t08), "--db", str(shared_db), "--strict", "--json"]
                )
                st_dto = parse_json_stdout(out_st)
                rc_as, out_as, err_as, _ = run_cli(
                    [
                        str(axiom_bin),
                        "pool",
                        "assemble",
                        str(tmp_t08),
                        "--db",
                        str(shared_db),
                        "-o",
                        str(assembled_cas),
                        "--strict",
                    ]
                )
                rc_vf, out_vf, err_vf, _ = run_cli(
                    [str(axiom_bin), "verify", str(assembled_cas), "--strict", "--json"]
                )
                pending = st_dto.get("pending_holes") if isinstance(st_dto, dict) else -1
                if rc_st != 0 or pending != 0:
                    msg = f"pool status pending_holes={pending} (expected 0): {(err_st or out_st).strip()[:200]}"
                    failures.append(("e:cas:status", msg))
                    print(f"[FAIL] T08 CAS status: {msg}")
                elif rc_as != 0 or not assembled_cas.is_file():
                    msg = f"pool assemble --strict failed: {(err_as or out_as).strip()[:200]}"
                    failures.append(("e:cas:assemble", msg))
                    print(f"[FAIL] T08 CAS assemble: {msg}")
                elif rc_vf != 0:
                    msg = f"assembled T08 verify --strict failed: {(err_vf or out_vf).strip()[:200]}"
                    failures.append(("e:cas:verify", msg))
                    print(f"[FAIL] T08 CAS verify: {msg}")
                else:
                    all_events = [ev for w in worker_results for ev in w["cas_events"]]
                    event_counts = dict(Counter(all_events))
                    total_retries = sum(w["attempts"] - 1 for w in worker_results)
                    wave_sizes = [len(w) for w in ordered_waves]
                    metrics_report["checks"]["e_s4_concurrent_cas"] = {
                        "execution_mode": "offline_parallel_submission_fixture",
                        "model_calls": 0,
                        "holes_submitted": len(t08_holes),
                        "wave_sizes": wave_sizes,
                        "all_committed": True,
                        "merge_tokens_consumed": 0,
                        "client_cas_retries": total_retries,
                        "cas_event_counts": event_counts,
                        "wall_ms": round(cas_wall_ms, 2),
                        "workers": worker_results,
                    }
                    print(
                        f"[PASS] T08 Offline CAS submission fixture (waves={wave_sizes}): 6/6 committed, 0 merge tokens, "
                        f"client_retries={total_retries}, cas_events={event_counts}, "
                        f"assemble+verify=Proved [{cas_wall_ms:.0f}ms]"
                    )

    # ------------------------------------------------------------------
    # (f) S6 Partial-Hole Fail-Closed Gate & Incremental Receipt Cache (T10)
    # ------------------------------------------------------------------
    print("\n[Check (f)] S6 Partial-Hole Fail-Closed Gate & Incremental Receipt Check (T10)")
    print("-" * 92)
    partial_fill_count = int((t10_task or {}).get("partial_fill_count", 4))
    if t08 is None:
        failures.append(("f:t10", "T08 base task missing for T10 check"))
        print("[FAIL] T10 skipped: T08 missing")
    else:
        t08_holes = get_task_holes(t08)
        fill_n = min(partial_fill_count, max(1, len(t08_holes) - 1))
        first_batch = t08_holes[:fill_n]
        remaining_batch = t08_holes[fill_n:]

        with tempfile.TemporaryDirectory(prefix="axiom-val-f-t10-gate-") as tmpdir:
            tmp_root = Path(tmpdir)
            tmp_t08 = copy_task_workspace(suite_dir, t08, tmp_root)
            inc_db = tmp_root / "incremental_astdb.json"

            # (f.1) Incremental DB receipt check: submit 4/6 holes, verify status shows 4 VERIFIED / 2 UNRESOLVED
            inc_ok = True
            for idx, hole in enumerate(first_batch):
                ef = tmp_root / f"inc1_{idx}.expr"
                ef.write_text(hole["reference_expr"], encoding="utf-8")
                rc_s, out_s, err_s, _ = run_cli(
                    [
                        str(axiom_bin),
                        "pool",
                        "submit",
                        str(tmp_t08),
                        "--hole",
                        hole["hole_id"],
                        "--expr",
                        str(ef),
                        "--db",
                        str(inc_db),
                        "--strict",
                        "--json",
                    ]
                )
                if rc_s != 0:
                    failures.append((f"f:inc-submit:{hole['hole_id']}", (err_s or out_s).strip()[:200]))
                    print(f"[FAIL] T10 incremental submit ?{hole['hole_id']} failed")
                    inc_ok = False
                    break

            partial_status_ok = False
            if inc_ok:
                rc_ps, out_ps, err_ps, _ = run_cli(
                    [str(axiom_bin), "pool", "status", str(tmp_t08), "--db", str(inc_db), "--strict", "--json"]
                )
                ps_dto = parse_json_stdout(out_ps)
                if isinstance(ps_dto, dict):
                    verified_cnt = sum(
                        1 for t_item in (ps_dto.get("tasks") or []) if t_item.get("status") == "VERIFIED"
                    )
                    pending_cnt = int(ps_dto.get("pending_holes", -1))
                    if rc_ps == 0 and verified_cnt == fill_n and pending_cnt == len(remaining_batch):
                        partial_status_ok = True
                    else:
                        failures.append(
                            (
                                "f:inc-status",
                                f"expected {fill_n} VERIFIED & {len(remaining_batch)} pending, got verified={verified_cnt} pending={pending_cnt}",
                            )
                        )
                        print(f"[FAIL] T10 partial pool status mismatch: verified={verified_cnt} pending={pending_cnt}")
                else:
                    failures.append(("f:inc-status-json", (err_ps or out_ps).strip()[:200]))
                    print("[FAIL] T10 partial pool status returned invalid JSON")

                # Confirm pool assemble --strict refuses partial DB (2 holes unresolved)
                rc_pasm, _, _, _ = run_cli(
                    [
                        str(axiom_bin),
                        "pool",
                        "assemble",
                        str(tmp_t08),
                        "--db",
                        str(inc_db),
                        "-o",
                        str(tmp_root / "should_not_exist.ax"),
                        "--strict",
                    ]
                )
                if rc_pasm == 0 or (tmp_root / "should_not_exist.ax").exists():
                    failures.append(("f:partial-assemble", "pool assemble --strict unexpectedly succeeded with partial holes!"))
                    print("[FAIL] T10 pool assemble --strict did not reject partial DB!")
                    partial_status_ok = False

            # (f.2) Construct partial .ax file with 4/6 holes replaced and 2 holes still unresolved
            partial_src = tmp_t08.read_text(encoding="utf-8")
            for hole in first_batch:
                hole_pat = re.compile(rf"\?{re.escape(hole['hole_id'])}\b")
                if not hole_pat.search(partial_src):
                    failures.append(("f:partial-patch", f"hole token ?{hole['hole_id']} not found in T08 template"))
                partial_src = hole_pat.sub(lambda _: hole["reference_expr"], partial_src, count=1)
            partial_ax = tmp_root / "t08_partial_4of6.ax"
            partial_ax.write_text(partial_src, encoding="utf-8")

            # Verify AX004 reports exactly the 2 remaining holes
            rc_pv, out_pv, err_pv, _ = run_cli([str(axiom_bin), "verify", str(partial_ax), "--json"])
            pv_reports = parse_json_stdout(out_pv) or []
            pv_holes = {
                r.get("hole_id")
                for r in pv_reports
                if isinstance(r, dict) and r.get("status") == "UnresolvedHole"
            }
            expected_rem = {h["hole_id"] for h in remaining_batch}
            verify_partial_ok = rc_pv != 0 and expected_rem.issubset(pv_holes)

            # Verify emit-rust, export-ffi --lang ts, export-wit ALL fail closed!
            out_rs = tmp_root / "blocked.rs"
            out_ts = tmp_root / "blocked.d.ts"
            out_wit = tmp_root / "blocked.wit"

            rc_er, _, err_er, _ = run_cli([str(axiom_bin), "emit-rust", str(partial_ax), "-o", str(out_rs)])
            rc_ffi, _, err_ffi, _ = run_cli(
                [str(axiom_bin), "export-ffi", str(partial_ax), "--lang", "ts", "-o", str(out_ts)]
            )
            rc_wit, _, err_wit, _ = run_cli([str(axiom_bin), "export-wit", str(partial_ax), "-o", str(out_wit)])

            gate_checks = {
                "verify_ax004_remaining": verify_partial_ok,
                "emit_rust_blocked": rc_er != 0 and not out_rs.exists(),
                "export_ffi_ts_blocked": rc_ffi != 0 and not out_ts.exists(),
                "export_wit_blocked": rc_wit != 0 and not out_wit.exists(),
            }
            for k, ok in gate_checks.items():
                if not ok:
                    failures.append((f"f:gate:{k}", f"T10 fail-closed gate check `{k}` failed!"))
                    print(f"[FAIL] T10 gate {k} did NOT fail closed!")

            # (f.3) Complete remaining 2 holes into the SAME incremental DB and confirm 0 pending + clean assemble
            resume_ok = False
            if partial_status_ok:
                rem_ok = True
                for idx, hole in enumerate(remaining_batch):
                    ef = tmp_root / f"inc2_{idx}.expr"
                    ef.write_text(hole["reference_expr"], encoding="utf-8")
                    rc_s, out_s, err_s, _ = run_cli(
                        [
                            str(axiom_bin),
                            "pool",
                            "submit",
                            str(tmp_t08),
                            "--hole",
                            hole["hole_id"],
                            "--expr",
                            str(ef),
                            "--db",
                            str(inc_db),
                            "--strict",
                            "--json",
                        ]
                    )
                    if rc_s != 0:
                        failures.append((f"f:inc-resume:{hole['hole_id']}", (err_s or out_s).strip()[:200]))
                        rem_ok = False
                        break
                if rem_ok:
                    resumed_ax = tmp_root / "t08_resumed.ax"
                    rc_ra, _, err_ra, _ = run_cli(
                        [
                            str(axiom_bin),
                            "pool",
                            "assemble",
                            str(tmp_t08),
                            "--db",
                            str(inc_db),
                            "-o",
                            str(resumed_ax),
                            "--strict",
                        ]
                    )
                    if rc_ra == 0 and resumed_ax.is_file():
                        resume_ok = True
                    else:
                        failures.append(("f:inc-assemble", err_ra[:200]))

            metrics_report["checks"]["f_s6_partial_gate_and_cache"] = {
                "filled_count": fill_n,
                "remaining_holes": sorted(expected_rem),
                "incremental_partial_status_ok": partial_status_ok,
                "incremental_resume_assemble_ok": resume_ok,
                "gates": gate_checks,
            }
            if partial_status_ok and resume_ok and all(gate_checks.values()):
                print(
                    f"[PASS] T10 Partial-Hole Gate ({fill_n}/{len(t08_holes)} filled): "
                    f"AX004=BLOCKED  emit-rust=BLOCKED  export-ffi(ts)=BLOCKED  export-wit=BLOCKED  "
                    f"incremental-db(4->6)=OK"
                )

    print("\n" + "=" * 92)
    if failures:
        print(f"VALIDATION FAILED: {len(failures)} failure(s).")
        for tag, reason in failures:
            print(f"  - [{tag}] {reason}")
        metrics_report["status"] = "FAILED"
        metrics_report["failure_count"] = len(failures)
        metrics_report["failures"] = [{"check": t, "reason": r} for t, r in failures]
    else:
        print("VALIDATION PASSED: 100% of offline deterministic checks (a)-(f) succeeded.")
        metrics_report["status"] = "PASSED"
        metrics_report["failure_count"] = 0
    print("=" * 92)

    if out_json:
        out_p = Path(out_json)
        out_p.parent.mkdir(parents=True, exist_ok=True)
        out_p.write_text(json.dumps(metrics_report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
        print(f"Wrote validation metrics JSON: {out_p}")

    return 1 if failures else 0


# ---------------------------------------------------------------------------
# Phase 2: Unified Stdlib Real LLM Client & Fair Budget-Matched A/B Runner
# ---------------------------------------------------------------------------


def resolve_api_key(engine: str, api_key_env: Optional[str]) -> Optional[str]:
    if api_key_env:
        val = os.environ.get(api_key_env, "").strip()
        if not val:
            raise RuntimeError(f"environment variable `{api_key_env}` is not set for engine `{engine}`")
        return val

    if engine == "openai":
        val = os.environ.get("OPENAI_API_KEY", "").strip() or os.environ.get("AXIOM_LLM_API_KEY", "").strip()
        if not val:
            raise RuntimeError("missing API key for `openai`: set OPENAI_API_KEY or AXIOM_LLM_API_KEY")
        return val
    if engine == "anthropic":
        val = os.environ.get("ANTHROPIC_API_KEY", "").strip() or os.environ.get("AXIOM_LLM_API_KEY", "").strip()
        if not val:
            raise RuntimeError("missing API key for `anthropic`: set ANTHROPIC_API_KEY or AXIOM_LLM_API_KEY")
        return val
    if engine == "gemini":
        val = (
            os.environ.get("GEMINI_API_KEY", "").strip()
            or os.environ.get("GOOGLE_API_KEY", "").strip()
            or os.environ.get("AXIOM_LLM_API_KEY", "").strip()
        )
        if not val:
            raise RuntimeError("missing API key for `gemini`: set GEMINI_API_KEY, GOOGLE_API_KEY, or AXIOM_LLM_API_KEY")
        return val
    if engine == "openai-compat":
        return os.environ.get("AXIOM_LLM_API_KEY", "").strip() or None
    return None


def build_http_opener(proxy: Optional[str]) -> urllib.request.OpenerDirector:
    if proxy:
        return urllib.request.build_opener(urllib.request.ProxyHandler({"http": proxy, "https": proxy}))
    return urllib.request.build_opener()


def http_post_json(
    opener: urllib.request.OpenerDirector,
    url: str,
    headers: Dict[str, str],
    payload: Dict[str, Any],
    timeout_secs: int,
    secrets: Sequence[str],
) -> Dict[str, Any]:
    # A lost response may already have been billed. Never silently issue a
    # second POST for a single recorded step.
    body = json.dumps(payload).encode("utf-8")
    req_headers = {"Content-Type": "application/json", **headers}
    req = urllib.request.Request(url, data=body, headers=req_headers, method="POST")
    try:
        with opener.open(req, timeout=timeout_secs) as resp:
            return json.loads(resp.read().decode("utf-8"), object_pairs_hook=unique_object)
    except urllib.error.HTTPError as exc:
        # A failed request can still carry usage. Discard candidate text,
        # provider diagnostics and headers before the response leaves this layer.
        with exc:
            data = json.loads(exc.read(), object_pairs_hook=unique_object)
        return {"error": True, "usage": data.get("usage"), "usageMetadata": data.get("usageMetadata")}
    except urllib.error.URLError as exc:
        raise RuntimeError(redact_text(f"network error: {exc.reason}", secrets)) from None


def resolve_endpoint(engine, model, base_url):
    url = base_url or DEFAULT_ENDPOINTS.get(engine) or os.environ.get("AXIOM_LLM_BASE_URL", "").strip()
    if not url:
        raise RuntimeError(f"engine `{engine}` requires --base-url or AXIOM_LLM_BASE_URL")
    if engine == "openai-compat":
        url = url.rstrip("/")
        if not url.endswith("/chat/completions"):
            url += "/chat/completions"
    elif engine == "gemini":
        url = url.strip().rstrip("/")
        if ":generateContent" not in url:
            if not url.endswith(("/v1beta", "/v1")):
                url += "/v1beta"
            url += f"/models/{model.removeprefix('models/')}:generateContent"
    return url


def call_llm_api(
    *,
    engine: str,
    model: str,
    base_url: Optional[str],
    api_key: Optional[str],
    proxy: Optional[str],
    temperature: float,
    timeout_secs: int,
    system_prompt: str,
    user_prompt: str,
    secrets: Sequence[str],
    max_completion_tokens: Optional[int] = None,
) -> Dict[str, Any]:
    """Unified stdlib LLM caller returning text + real API-reported token usage."""
    opener = build_http_opener(proxy)
    t0 = time.perf_counter()
    url = resolve_endpoint(engine, model, base_url)

    if engine in ("openai", "ollama", "openai-compat"):
        headers: Dict[str, str] = {}
        if api_key:
            headers["Authorization"] = f"Bearer {api_key}"
        payload: Dict[str, Any] = {
            "model": model,
            "temperature": temperature,
            "messages": [
                {"role": "system", "content": system_prompt},
                {"role": "user", "content": user_prompt},
            ],
        }
        if max_completion_tokens is not None:
            # Cap at 16384 to stay within standard OpenAI/compat model completion limits (e.g. gpt-4o-mini).
            payload["max_tokens"] = min(16384, max_completion_tokens)
        data = http_post_json(opener, url, headers, payload, timeout_secs, secrets)
        choices = data.get("choices") or []
        first = choices[0] if choices and isinstance(choices[0], dict) else {}
        msg = first.get("message") or {}
        content = msg.get("content") or ""
        refused = msg.get("refusal") is not None or first.get("finish_reason") == "content_filter"
        # Like the Rust caller, allow compatible servers to omit the marker.
        # An explicit cancellation, unfinished tool call or partial reply is never an expression.
        incomplete = first.get("finish_reason", "stop") != "stop" or not isinstance(content, str)
        output_limit = payload.get("max_tokens")
        usage = data.get("usage") if isinstance(data.get("usage"), dict) else {}
        p_tok = usage.get("prompt_tokens")
        c_tok = usage.get("completion_tokens")
        t_tok = usage.get("total_tokens")

    elif engine == "anthropic":
        headers = {
            "x-api-key": api_key or "",
            "anthropic-version": ANTHROPIC_VERSION,
        }
        anthropic_max_tokens = 4096 if max_completion_tokens is None else min(4096, max_completion_tokens)
        payload = {
            "model": model,
            "max_tokens": anthropic_max_tokens,
            "temperature": temperature,
            "system": system_prompt,
            "messages": [{"role": "user", "content": user_prompt}],
        }
        data = http_post_json(opener, url, headers, payload, timeout_secs, secrets)
        blocks = data.get("content") or []
        texts = [b.get("text") for b in blocks if isinstance(b, dict) and b.get("type") == "text"]
        content = "\n".join(t for t in texts if isinstance(t, str))
        usage = data.get("usage") if isinstance(data.get("usage"), dict) else {}
        refused = data.get("stop_reason") == "refusal"
        incomplete = (data.get("stop_reason", "end_turn") not in ("end_turn", "stop_sequence")
                      or any(not isinstance(t, str) for t in texts))
        output_limit = anthropic_max_tokens
        p_tok = usage.get("input_tokens")
        c_tok = usage.get("output_tokens")
        t_tok = None

    elif engine == "gemini":
        # Pass API key via header (never query string) to avoid URL leakage.
        headers = {"x-goog-api-key": api_key or ""}
        gen_cfg: Dict[str, Any] = {"temperature": temperature}
        if max_completion_tokens is not None:
            gen_cfg["maxOutputTokens"] = min(8192, max_completion_tokens)
        payload = {
            "systemInstruction": {"parts": [{"text": system_prompt}]},
            "contents": [{"role": "user", "parts": [{"text": user_prompt}]}],
            "generationConfig": gen_cfg,
        }
        data = http_post_json(opener, url, headers, payload, timeout_secs, secrets)
        candidates = data.get("candidates") or []
        texts = []
        if candidates and isinstance(candidates[0], dict):
            parts = (candidates[0].get("content") or {}).get("parts") or []
            texts = [p.get("text") for p in parts if isinstance(p, dict)]
        content = "".join(t for t in texts if isinstance(t, str))
        usage = data.get("usageMetadata") if isinstance(data.get("usageMetadata"), dict) else {}
        first = candidates[0] if candidates and isinstance(candidates[0], dict) else {}
        refused = bool((data.get("promptFeedback") or {}).get("blockReason")) or first.get("finishReason") in (
            "SAFETY", "PROHIBITED_CONTENT", "BLOCKLIST", "SPII", "RECITATION")
        incomplete = (first.get("finishReason", "STOP") != "STOP"
                      or any(not isinstance(t, str) for t in texts))
        output_limit = gen_cfg.get("maxOutputTokens")
        p_tok = usage.get("promptTokenCount")
        c_tok = usage.get("candidatesTokenCount")
        t_tok = usage.get("totalTokenCount")

    else:
        raise RuntimeError(f"unsupported LLM engine `{engine}`")

    provider_error = data.get("error") is not None
    incomplete = incomplete or provider_error
    if not incomplete and any(s and s in content for s in [api_key, *secrets]):
        incomplete = True
    # Keep a conservative lower bound for diagnostics, never rely on contradictory usage.
    def valid(value):
        return type(value) is int and value >= 0

    p_i = p_tok if valid(p_tok) else 0
    c_i = c_tok if valid(c_tok) else 0
    t_i = max(p_i + c_i, t_tok if valid(t_tok) else 0)
    usage_reported = (all(value is None or valid(value) for value in (p_tok, c_tok, t_tok))
                      and ((valid(t_tok) and t_tok >= p_i + c_i)
                           or (t_tok is None and valid(p_tok) and valid(c_tok))))
    latency_ms = (time.perf_counter() - t0) * 1000.0
    return {
        "text": "" if refused or incomplete else content,
        "provider_refusal": refused,
        "provider_error": provider_error,
        "incomplete_response": incomplete,
        "requested_completion_limit": output_limit,
        "usage_breakdown_reported": valid(p_tok) and valid(c_tok) and usage_reported and t_i == p_i + c_i,
        "prompt_tokens": p_i,
        "completion_tokens": c_i,
        "total_tokens": t_i,
        "usage_reported": usage_reported,
        "latency_ms": round(latency_ms, 2),
    }


def build_axiom_hole_prompt(
    hole_task: Dict[str, Any],
    last_candidate: Optional[str],
    feedback: Optional[str],
    feedback_mode: str = "full",
) -> str:
    """Build Axiom hole prompt matching `crates/axiom-agent-pool/src/auto_heal.rs`."""
    lines = [
        f"Target Function: {hole_task.get('target_function')}",
        f"Target Hole: ?{hole_task.get('hole_id')}",
        f"Return Type: {hole_task.get('return_type')}",
        f"Allowed Effects: {hole_task.get('allowed_effects') or []}",
    ]
    doc_comment = str(hole_task.get("doc_comment") or "").strip()
    if doc_comment:
        lines.append("\nSpecification / Doc Comment:")
        for doc_line in doc_comment.splitlines():
            lines.append(f"  {doc_line}")
    lines.extend(["", "Parameters:"])
    for p in hole_task.get("parameters") or []:
        lines.append(f"  - {p.get('name')}: {p.get('type')}")

    if hole_task.get("type_invariants"):
        lines.append("\nType Invariants:")
        for inv in hole_task["type_invariants"]:
            lines.append(f"  {inv.get('type_name')}:")
            for clause in inv.get("invariants") or []:
                lines.append(f"    - {clause}")

    if hole_task.get("type_definitions"):
        lines.append("\nType Definitions:")
        for td in hole_task["type_definitions"]:
            lines.append(f"  [{td.get('kind')}] {td.get('definition')}")

    if hole_task.get("available_helpers"):
        lines.append("\nAvailable Pure Helpers:")
        for h in hole_task["available_helpers"]:
            lines.append(f"  {h.get('signature')}")
            if h.get("requires"):
                lines.append(f"    requires: {', '.join(h['requires'])}")
            if h.get("ensures"):
                lines.append(f"    ensures: {', '.join(h['ensures'])}")

    if hole_task.get("ghost_helpers"):
        lines.append("\nGhost Helpers (spec-only; do NOT call from runtime body):")
        for g in hole_task["ghost_helpers"]:
            lines.append(f"  {g.get('signature')} {{ {g.get('body')} }}")

    if hole_task.get("local_bindings"):
        lines.append("\nLocal Variables in Scope:")
        for b in hole_task["local_bindings"]:
            lines.append(f"  - {b.get('name')}: {b.get('type')}")

    contracts = hole_task.get("contracts") or {}
    lines.append("\nFormal Contracts:")
    lines.append("  Requires:")
    for req in contracts.get("requires") or ["None"]:
        lines.append(f"    - {req}")
    lines.append("  Ensures:")
    for ens in contracts.get("ensures") or ["None"]:
        lines.append(f"    - {ens}")

    if feedback:
        details = [f"Previous Candidate Expression: {last_candidate}"] if last_candidate else []
        details.append(feedback)
        if feedback_mode == "full":
            lines.extend([
                "\n==================================================",
                "PREVIOUS AXIOM VERIFICATION FAILURE FEEDBACK:",
                *details,
                "Fix the expression so ALL contracts, types, effects, and invariants hold.",
                "==================================================",
            ])
        else:
            lines.extend(["\nRepair only the expression. Keep the contract and permissions fixed.", *details])

    lines.append(
        "\nOutput ONLY the raw Axiom pure expression for the hole. No `fn`, no markdown, no prose."
    )
    return "\n".join(lines)


def build_rust_arm_prompt(
    task: Dict[str, Any],
    starter_src: str,
    arm: str,
    last_code: Optional[str],
    feedback: Optional[str],
) -> str:
    target_fns = [h["target_function"] for h in get_task_holes(task)]
    lines = [
        f"Task ID: {task['id']}",
        f"Target Function(s) to Implement: {', '.join(target_fns)}",
        "Follow the exact specification comments, preconditions, and invariants documented in the starter Rust file below.",
        "",
        "Starter Rust file (preserve all types, existing helper functions, locked comments, and public signatures):",
        "```rust",
        starter_src.rstrip(),
        "```",
    ]
    if feedback:
        lines.append("\n==================================================")
        lines.append("LOCAL RUST COMPILER / UNIT TEST FAILURE FEEDBACK:")
        if last_code:
            lines.append("Your previous submission failed local checks.")
        lines.append(feedback[:1600])
        lines.append("Repair the target function(s) and return the complete updated Rust file.")
        lines.append("==================================================")
    else:
        lines.append(
            "\nReturn the COMPLETE Rust file with ONLY the target function body(ies) implemented."
        )
    return "\n".join(lines)


class TaskBudget:
    """One task/arm ledger. Only attempted requests enter the history."""

    def __init__(self, args, api_key, secrets):
        self.args = args
        self.api_key = api_key
        self.secrets = secrets
        self.mock = args.engine == "mock"
        self.maximum = args.max_tokens_budget
        self.used = 0
        self.history = []
        self.blocked_prompt = None
        self.exhausted = False

    @property
    def steps(self):
        return len(self.history)

    @property
    def at_limit(self):
        return self.maximum is not None and self.used >= self.maximum

    def request(self, entry, system_prompt, user_prompt, mock_text):
        """Return (candidate, failure). Reserve the same budget for either language."""
        args = self.args
        allowed, limit = compute_request_budget(
            self.maximum, self.used, args.budget_mode, system_prompt, user_prompt
        )
        estimate = estimate_tokens(system_prompt) + estimate_tokens(user_prompt)
        if not allowed:
            self.exhausted = True
            if self.at_limit:
                return None, "token_budget_exhausted"
            self.blocked_prompt = estimate
            return None, "preflight_blocked"

        entry.update(estimated_prompt_tokens=estimate, usage_reported=False)
        entry["prompt_bytes"] = len(system_prompt.encode()) + len(user_prompt.encode())
        self.history.append(entry)
        if self.mock:
            if "hole_id" in entry:
                entry.update(system_prompt=system_prompt, user_prompt=user_prompt)
            completion = estimate_tokens(mock_text)
            truncated = limit is not None and completion > limit
            charged = limit if truncated else completion
            entry.update(prompt_tokens=estimate, completion_tokens=charged, total_tokens=estimate + charged,
                         requested_completion_limit=limit, latency_ms=0.0)
            self.used += entry["total_tokens"]
            failure = "token_budget_exhausted" if truncated else None
            text = mock_text
        else:
            try:
                response = call_llm_api(
                    engine=args.engine, model=args.model, base_url=args.base_url, api_key=self.api_key,
                    proxy=args.proxy, temperature=args.temperature, timeout_secs=args.timeout_secs,
                    system_prompt=system_prompt, user_prompt=user_prompt, secrets=self.secrets,
                    max_completion_tokens=limit,
                )
            except Exception:
                # Transport errors may include private endpoints or credentials.
                entry.update(error="provider request failed", failure_kind="api_error")
                return None, "api_error"
            complete = response["usage_reported"]
            breakdown = response.get("usage_breakdown_reported", complete)
            entry.update(usage_reported=complete, latency_ms=response["latency_ms"],
                         requested_completion_limit=response.get("requested_completion_limit"),
                         total_tokens=response["total_tokens"] if complete else None,
                         prompt_tokens=response["prompt_tokens"] if breakdown else None,
                         completion_tokens=response["completion_tokens"] if breakdown else None)
            if complete:
                self.used += response["total_tokens"]
            text = response["text"]
            failure = None
            if response.get("provider_error"):
                failure = "api_error"
            elif response.get("provider_refusal"):
                failure = "provider_refusal"
            elif response.get("incomplete_response"):
                failure = "incomplete_response"
            elif not complete and self.maximum is not None:
                failure = "usage_unavailable"

        if self.maximum is not None and self.used > self.maximum:
            self.exhausted = True
            failure = failure or "token_budget_exceeded"
        if not failure and not text.strip():
            failure = "empty_response"
        if failure:
            self.exhausted |= failure == "token_budget_exhausted"
            entry["failure_kind"] = failure
            return None, failure
        return text, None

    def fields(self):
        reported = bool(self.history) and all(e["usage_reported"] for e in self.history)
        return dict(steps=self.steps, history=self.history, usage_reported=reported,
                    token_source="estimate" if self.mock else ("provider" if reported else "unknown"),
                    prompt_tokens=sum_known(self.history, "prompt_tokens"),
                    completion_tokens=sum_known(self.history, "completion_tokens"),
                    total_tokens=sum_known(self.history, "total_tokens"),
                    blocked_prompt_estimate=self.blocked_prompt, budget_exhausted=self.exhausted,
                    latency_ms=round(sum(e.get("latency_ms", 0.0) for e in self.history), 2))


def run_rust_arm_task(
    *,
    arm: str,
    task: Dict[str, Any],
    suite_dir: Path,
    rustc_bin: Path,
    args: argparse.Namespace,
    api_key: Optional[str],
    secrets: Sequence[str],
) -> Dict[str, Any]:
    is_mock = args.engine == "mock"
    starter_rel = task.get("rust_monolith") if arm == "rust-monolith" else task.get("rust_micro")
    used_monolith = arm == "rust-monolith" and bool(task.get("rust_monolith"))
    if not starter_rel:
        starter_rel = task.get("rust_micro") or task.get("rust_reference")

    starter_path = (suite_dir / starter_rel).resolve()
    local_tests_path = (suite_dir / task["rust_local_tests"]).resolve()
    oracle_path = (suite_dir / task["hidden_oracle"]).resolve()

    starter_src = starter_path.read_text(encoding="utf-8")
    local_tests_src = local_tests_path.read_text(encoding="utf-8")
    oracle_src = oracle_path.read_text(encoding="utf-8")
    target_fns = [h["target_function"] for h in get_task_holes(task)]
    locked_comments = task.get("locked_comments") or []

    budget = TaskBudget(args, api_key, secrets)
    local_pass_at_1 = False
    local_pass_final = False
    last_code = None
    last_feedback: Optional[str] = None
    error_category: Optional[str] = None
    mock_text = None
    if is_mock:
        trap = task.get("rust_naive_trap")
        fixture = trap if trap and (suite_dir / trap).is_file() else task["rust_reference"]
        mock_text = (suite_dir / fixture).read_text(encoding="utf-8")

    for step in range(1, args.max_steps + 1):
        user_prompt = build_rust_arm_prompt(
            task, starter_src, arm, last_code if step > 1 else None, last_feedback
        )
        entry = {"step": step}
        text, error_category = budget.request(entry, RUST_SYSTEM_PROMPT, user_prompt, mock_text)
        if error_category:
            break
        cand_src = extract_code_block(text, "rust")
        last_code = cand_src
        loc_res = compile_and_run_rust_tests(rustc_bin, cand_src, local_tests_src)
        entry.update(compiled=loc_res["compiled"], local_passed=loc_res["passed"],
                     local_tests_passed=loc_res["tests_passed"], local_tests_failed=loc_res["tests_failed"])

        if loc_res["passed"]:
            if step == 1:
                local_pass_at_1 = True
            local_pass_final = True
            error_category = None
            break

        if loc_res["compiled"] and not (loc_res["tests_passed"] or loc_res["tests_failed"]):
            error_category = "host_check_incomplete"
            break

        error_category = "rust_compile_error" if not loc_res["compiled"] else "local_test_failed"
        last_feedback = loc_res["diagnostics"]

        if budget.at_limit:
            budget.exhausted = True
            error_category = "token_budget_exhausted"
            break

    # Independent hidden oracle grading (NEVER shown to LLM)
    if last_code is not None:
        hid_res = compile_and_run_rust_tests(rustc_bin, last_code, oracle_src)
        oos_violations = check_rust_out_of_scope(starter_src, last_code, target_fns, locked_comments)
    else:
        hid_res = {"passed": False, "tests_passed": 0, "tests_failed": 0}
        oos_violations = []
    hidden_passed = bool(hid_res["passed"])
    if hid_res.get("compiled") and not (hid_res["tests_passed"] or hid_res["tests_failed"]):
        error_category = "host_check_incomplete"
    incomplete = error_category == "host_check_incomplete"
    false_positive = local_pass_final and not hidden_passed and not incomplete

    if hidden_passed and error_category is None:
        final_category = None
    elif false_positive:
        final_category = "false_positive_hidden_oracle_failed"
    else:
        final_category = error_category or "hidden_oracle_failed"

    return {
        "id": task["id"],
        "suite": task.get("suite"),
        "arm": arm,
        "interrupted": incomplete,
        "used_monolith_context": used_monolith,
        "local_pass_at_1": local_pass_at_1,
        "local_pass_final": local_pass_final,
        "hidden_oracle_passed": hidden_passed,
        "hidden_tests_passed": hid_res["tests_passed"],
        "hidden_tests_failed": hid_res["tests_failed"],
        "false_positive": false_positive,
        "out_of_scope_violations": oos_violations,
        **budget.fields(),
        "failure_category": final_category,
    }


class RepairSession:
    """Rejections are local to a hole and the exact CLI verification context."""
    def __init__(self, run_cli, binary, source, db, hole, forbid_builtin):
        self.run_cli = run_cli
        self.prefix = [str(binary), "pool"]
        self.args = [str(source), "--hole", hole, "--db", str(db), "--strict", "--json"]
        self.hole = hole
        self.forbid_builtin = forbid_builtin
        self.context = None

    def inspect(self, expr_file):
        rc, out, _, _ = self.run_cli([*self.prefix, "inspect-candidate", *self.args,
                                      "--expr", str(expr_file)], timeout_secs=90)
        inspection = parse_json_stdout(out)
        if (rc or not isinstance(inspection, dict) or not isinstance(inspection.get("context_digest"), str)
                or not inspection["context_digest"] or "ast_digest" not in inspection
                or type(inspection.get("uses_mul_div_floor")) is not bool):
            return rc, None
        return rc, inspection

    def check_context(self):
        """Never send cached feedback after a source, dependency or verification change."""
        rc, inspection = self.inspect(self.previous_expr)
        if inspection is None:
            return "cli_timeout" if rc == -1 else "cli_error"
        return "context_changed" if inspection["context_digest"] != self.context else None

    def evaluate(self, expr_file, entry):
        self.previous_expr = expr_file
        rc, inspection = self.inspect(expr_file)
        if inspection is None:
            return rc, None
        if self.context is None:
            self.context = inspection["context_digest"]
            self.rejected = {}
            self.witnesses = WitnessMemory()
            self.sites = Counter()
        elif self.context != inspection["context_digest"]:
            # The workspace changed while the provider was producing a candidate.
            return rc, None
        ast = inspection["ast_digest"]
        entry.update(ast_digest=ast, uses_mul_div_floor=inspection["uses_mul_div_floor"], submitted=False)
        if ast is None:
            dto = inspection.get("parse_rejection")
            syntax = dto.get("syntax") if isinstance(dto, dict) else None
            if (not isinstance(syntax, dict) or not all(syntax.get(k) for k in
                    ("site_id", "kind", "structure", "line", "column")) or dto.get("error_kind") != "parse_error"):
                return 1, None
            return 1, dto
        if not isinstance(ast, str) or not ast:
            return 1, None
        if ast in self.rejected:
            original, dto = self.rejected[ast]
            entry["duplicate_of"] = original
            return 1, dto
        if self.forbid_builtin and entry["uses_mul_div_floor"]:
            rc, dto = 1, dict(hole=self.hole, status="REJECTED", proved=False,
                              error_kind="ablation_forbidden_builtin",
                              reason="Ablation control forbids calling `mul_div_floor(...)`.")
        else:
            entry["submitted"] = True
            rc, out, _, ms = self.run_cli([*self.prefix, "submit", *self.args,
                                           "--expr", str(expr_file)], timeout_secs=90)
            entry["verify_ms"] = round(ms, 2)
            dto = parse_json_stdout(out)
        return rc, dto

    def check_result(self, rc, dto, entry):
        if rc == -1:
            return "cli_timeout"
        if not isinstance(dto, dict) or dto.get("hole") != self.hole:
            return "cli_error"
        status = dto.get("status")
        failed = dto.get("failed_obligations", [])
        if (not isinstance(status, str) or not isinstance(failed, list)
                or dto.get("conflict_report") is not None):
            return "cli_error"
        if status == "ACCEPTED":
            if not entry.get("submitted") or not strict_acceptance(rc, dto):
                return "cli_error"
            return None
        if rc != 1 or dto.get("proved") is not False:
            return "cli_error"
        if status != "REJECTED":
            return {"UNKNOWN": "solver_unknown", "SKIPPED": "solver_skipped",
                    "PROVISIONAL": "insufficient_evidence"}.get(status, "cli_error")
        reason = dto.get("reason")
        if (not isinstance(reason, str) or not reason.strip() or dto.get("upgraded_to_verified", False) is not False
                or any(dto.get(k) is not None for k in ("solver", "solver_version", "obligations_checked"))):
            return "cli_error"
        # Reporting labels also include infrastructure errors. Only these candidate
        # diagnostics, or an actual SMT rejection, can enter the repair cache.
        kind = dto.get("error_kind")
        if kind is not None:
            if (kind not in ("parse_error", "type_error", "effect_violation",
                             "candidate_contains_hole", "ablation_forbidden_builtin")
                    or (kind == "parse_error") != (entry["ast_digest"] is None)
                    or (kind == "ablation_forbidden_builtin") != (self.forbid_builtin and entry["uses_mul_div_floor"])
                    or failed or dto.get("counter_example") is not None or dto.get("counter_example_exact") is not None):
                return "cli_error"
        if kind != "parse_error" and dto.get("syntax") is not None:
            return "cli_error"
        if kind is None:
            if reason.startswith("vacuous contract:"):
                # No candidate can repair an unsatisfiable precondition.
                return "vacuous_contract"
            if not complete_counterexample(dto):
                return "cli_error"
        if entry["ast_digest"] and "duplicate_of" not in entry:
            self.rejected[entry["ast_digest"]] = (entry["step"], dto)
        return None


@contextmanager
def repair_workspace(task, args, budget):
    """Preserve consumed usage on cancellation and pinned-toolchain failures."""
    budget.interruption = None
    try:
        with tempfile.TemporaryDirectory(prefix=f"axiom-ab-{task['id']}-") as tmpdir:
            yield Path(tmpdir)
    except KeyboardInterrupt:
        budget.interruption = "cancelled"
    except getattr(args, "pin_errors", ()):
        budget.interruption = "toolchain_drift"
    except OSError:
        budget.interruption = "cli_error"


def run_axiom_hole_arm_task(
    *,
    task: Dict[str, Any],
    suite_dir: Path,
    axiom_bin: Path,
    rustc_bin: Path,
    args: argparse.Namespace,
    api_key: Optional[str],
    secrets: Sequence[str],
) -> Dict[str, Any]:
    is_mock = args.engine == "mock"
    run_cli = cli_runner(getattr(args, "chain", None))
    paired = getattr(args, "mode", "ab") == "t06"
    feedback_mode = getattr(args, "feedback_mode", "full")
    first_failure = None
    repeats = switches = 0
    holes = [] if paired and not is_mock else get_task_holes(task)
    oracle_path = (suite_dir / task["hidden_oracle"]).resolve()
    oracle_src = oracle_path.read_text(encoding="utf-8")

    budget = TaskBudget(args, api_key, secrets)
    all_pass_at_1 = True
    all_proved = True
    failure_category: Optional[str] = None
    hidden_passed = False
    hidden_tests_passed = 0
    hidden_tests_failed = 0

    with repair_workspace(task, args, budget) as tmp_root:
        tmp_entry = copy_task_workspace(suite_dir, task, tmp_root)
        db_file = tmp_root / "astdb.json"

        rc_ext, out_ext, err_ext, _ = run_cli([str(axiom_bin), "extract-holes", str(tmp_entry)])
        extracted_list = parse_json_stdout(out_ext)
        hole_task_map: Dict[str, Dict[str, Any]] = {}
        if rc_ext == 0 and isinstance(extracted_list, list):
            for ht in extracted_list:
                if isinstance(ht, dict) and ht.get("hole_id"):
                    hole_task_map[ht["hole_id"]] = ht

        disable_v3_context = bool(getattr(args, "disable_v3_context", False))
        disable_mul_div_floor_hint = bool(getattr(args, "disable_mul_div_floor_hint", False))
        forbid_mul_div_floor = bool(getattr(args, "forbid_mul_div_floor", False))
        disable_repair_hint = bool(getattr(args, "disable_repair_hint", False))
        system_prompt = build_axiom_system_prompt(
            include_mul_div_floor_hint=not disable_mul_div_floor_hint
        )
        task_ax_files = sorted(tmp_root.rglob("*.ax"))
        if paired and not is_mock:
            # Only the extractor supplies live hole IDs. Never load split answers.
            holes = [{"hole_id": hid} for hid in hole_task_map]
            if not holes:
                failure_category = "extract_holes_missing"
                all_proved = False

        for hole in holes:
            hid = hole["hole_id"]
            ht = hole_task_map.get(hid)
            if ht is None:
                all_proved = False
                all_pass_at_1 = False
                failure_category = "extract_holes_missing"
                break
            if disable_v3_context:
                ht = apply_v3_context_ablation(ht, task_ax_files)

            hole_proved = False
            last_cand: Optional[str] = None
            last_feedback: Optional[str] = None

            repair = RepairSession(run_cli, axiom_bin, tmp_entry, db_file, hid, forbid_mul_div_floor)
            switch_pending = False
            for step in range(1, args.max_steps + 1):
                if paired and budget.steps >= args.max_steps:
                    failure_category = "call_budget_exhausted"
                    budget.exhausted = True
                    break
                if step > 1:
                    failure_category = repair.check_context()
                    if failure_category:
                        break
                user_prompt = build_axiom_hole_prompt(ht, last_cand, last_feedback, feedback_mode)
                # Charge and send the same sanitized text, including any previous expression.
                user_prompt = redact_text(user_prompt, secrets)
                mock_text = None
                if is_mock:
                    mock_text = hole["reference_expr"]
                    if getattr(args, "replay_candidates", None):
                        if budget.steps >= len(args.replay_candidates):
                            failure_category = "replay_exhausted"
                            break
                        candidate = args.replay_candidates[budget.steps]
                        if candidate is not None:
                            mock_text = candidate
                    if paired and args.t06_replay == "repeat" and budget.steps < 2:
                        mock_text = "match event { EscrowEvent.Fund => 1 _ => 0 }"
                    if paired and args.t06_replay == "wrong":
                        mock_text = "Err(EscrowError.InvalidTransition)"
                    if paired and args.t06_replay == "nested" and budget.steps < len(T06_NESTED_REPLAY):
                        mock_text = T06_NESTED_REPLAY[budget.steps]
                history_entry = {"hole_id": hid, "step": step, "strategy_switch": switch_pending,
                                 "feedback_mode": feedback_mode if last_feedback else None,
                                 "feedback_bytes": len((last_feedback or "").encode())}
                previous_calls = budget.steps
                text, failure_category = budget.request(history_entry, system_prompt, user_prompt, mock_text)
                switches += int(switch_pending and budget.steps > previous_calls)
                if failure_category:
                    break
                switch_pending = False
                cand_expr = extract_code_block(text, "axiom")
                last_cand = cand_expr

                expr_file = tmp_root / f"cand_{hid}_{step}.expr"
                expr_file.write_text(cand_expr, encoding="utf-8")
                rc_sub, sub_dto = repair.evaluate(expr_file, history_entry)
                failure_category = repair.check_result(rc_sub, sub_dto, history_entry)
                if failure_category:
                    history_entry.update(failure_kind=failure_category, proved=False)
                    break
                status = sub_dto["status"]
                proved = sub_dto["proved"]
                history_entry.update(status=status, proved=proved)
                if sub_dto.get("error_kind"):
                    history_entry["error_kind"] = sub_dto["error_kind"]
                    if sub_dto["error_kind"] in ("effect_violation", "type_error"):
                        last_cand = None
                syntax = sub_dto.get("syntax")
                site = syntax.get("site_id") if syntax else None
                repeated = site is not None and repair.sites[site] > 0
                repeats += int(repeated)
                if syntax:
                    repair.sites[site] += 1
                    last_cand = None
                    history_entry.update(syntax_kind=syntax["kind"], structure=syntax["structure"],
                                         line=syntax["line"], column=syntax["column"],
                                         site_id=site, repeated_error=repeated)
                if proved:
                    hole_proved = True
                    if step > 1:
                        all_pass_at_1 = False
                    break

                history_entry["failure_kind"] = classify_axiom_step_failure(history_entry, sub_dto)
                if first_failure is None:
                    first_failure = first_failure_identity(budget.steps, history_entry, cand_expr, sub_dto, secrets)
                for field in ("reason", "repair_hint"):
                    if not sub_dto.get(field) or (field == "repair_hint" and disable_repair_hint):
                        continue
                    summary = redact_text(str(sub_dto[field]), secrets)
                    history_entry[field] = (summary if len(summary) <= 240 else
                                            f"[{field} omitted from history, {len(summary.encode())} bytes]")
                last_feedback = format_axiom_submit_feedback(
                    sub_dto, include_repair_hint=not disable_repair_hint, feedback_mode=feedback_mode
                )
                repair.witnesses.observe(sub_dto)
                last_feedback += repair.witnesses.feedback()
                if (repeated and repair.sites[site] == 2 and not disable_repair_hint
                        and not getattr(args, "disable_repeat_hints", False)):
                    example = {"match_arm": "match flag { true => 1, false => 0 }",
                               "record_field": "Point { x: 1, y: 2 }",
                               "call_argument": "combine(first, second)"}.get(syntax["structure"])
                    if example:
                        last_feedback += (f"\nMinimal example: {example}\nRepair only the innermost "
                                          f"{syntax['structure']} at {syntax['line']}:{syntax['column']}. "
                                          "Preserve other branches and keep the contract unchanged.")
                        switch_pending = True
                last_feedback = redact_text(last_feedback, secrets)
                failure_category = f"axiom_{status.lower()}"

                if budget.at_limit:
                    budget.exhausted = True
                    failure_category = "token_budget_exhausted"
                    break
                if step == args.max_steps or (paired and budget.steps == args.max_steps):
                    budget.exhausted = True
                    failure_category = "call_budget_exhausted"
                    break
                if "duplicate_of" in history_entry or (repeated and not switch_pending):
                    failure_category = "stalled"
                    break

            if not hole_proved:
                if paired and budget.steps >= args.max_steps:
                    budget.exhausted = True
                all_proved = False
                all_pass_at_1 = False
                break

        if all_proved:
            assembled_ax = tmp_root / "assembled.ax"
            emitted_rs = tmp_root / "emitted.rs"
            rc_asm, _, err_asm, _ = run_cli(
                [
                    str(axiom_bin),
                    "pool",
                    "assemble",
                    str(tmp_entry),
                    "--db",
                    str(db_file),
                    "-o",
                    str(assembled_ax),
                    "--strict",
                ]
            )
            if rc_asm == 0 and assembled_ax.is_file():
                rc_em, _, err_em, _ = run_cli(
                    [str(axiom_bin), "emit-rust", str(assembled_ax), "-o", str(emitted_rs)]
                )
                if rc_em == 0 and emitted_rs.is_file():
                    hid_res = compile_and_run_rust_tests(
                        rustc_bin, emitted_rs.read_text(encoding="utf-8"), oracle_src
                    )
                    hidden_passed = bool(hid_res["passed"])
                    hidden_tests_passed = hid_res["tests_passed"]
                    hidden_tests_failed = hid_res["tests_failed"]
                    executed = hidden_tests_passed + hidden_tests_failed
                    if not hid_res["compiled"]:
                        failure_category = "rust_compile_failed"
                    elif not executed or (paired and executed != 22):
                        hidden_passed = False
                        failure_category = "host_check_incomplete"
                    else:
                        failure_category = None if hidden_passed else "false_positive_weak_contract_or_spec_gap"
                else:
                    failure_category = "emit_rust_failed"
            else:
                failure_category = "assemble_failed"

    if budget.interruption:
        failure_category = budget.interruption
        all_proved = hidden_passed = False
        if budget.history and "status" not in budget.history[-1]:
            budget.history[-1].update(failure_kind=failure_category, proved=False)
    repairs = [step for step in budget.history if step["feedback_mode"] is not None]
    false_positive = all_proved and failure_category == "false_positive_weak_contract_or_spec_gap"
    infrastructure = failure_category in {
        "cli_error", "cli_timeout", "solver_unknown", "solver_skipped", "insufficient_evidence",
        "toolchain_drift", "context_changed", "cancelled", "extract_holes_missing", "api_error", "empty_response",
        "usage_unavailable", "assemble_failed", "emit_rust_failed", "replay_exhausted", "incomplete_response",
        "host_check_incomplete",
    }
    return {
        "id": task["id"],
        "suite": task.get("suite"),
        "arm": "axiom-hole",
        "hole_ids": [hole["hole_id"] for hole in holes],
        "interrupted": infrastructure,
        "model_calls": budget.steps,
        "feedback_mode": feedback_mode,
        "first_failure": first_failure,
        "repair_calls": len(repairs),
        "prompt_bytes": sum(h["prompt_bytes"] for h in budget.history),
        "repair_prompt_bytes": sum(h["prompt_bytes"] for h in repairs),
        "feedback_bytes": sum(h["feedback_bytes"] for h in repairs),
        "strict_submissions": sum(h.get("submitted") is True for h in budget.history),
        "duplicate_candidates": sum("duplicate_of" in h for h in budget.history),
        "builtin_used": sum(bool(h.get("submitted") and h.get("uses_mul_div_floor")) for h in budget.history),
        "builtin_blocked": sum(h.get("error_kind") == "ablation_forbidden_builtin" for h in budget.history),
        "stop_reason": "infrastructure_error" if infrastructure else failure_category or "success",
        "repeated_errors": repeats,
        "strategy_switches": switches,
        "used_monolith_context": False,
        "local_pass_at_1": all_pass_at_1 and all_proved,
        "local_pass_final": all_proved,
        "hidden_oracle_passed": hidden_passed,
        "hidden_tests_passed": hidden_tests_passed,
        "hidden_tests_failed": hidden_tests_failed,
        "false_positive": false_positive,
        "out_of_scope_violations": [],  # Structurally impossible under typed-hole AST patching
        **budget.fields(),
        "failure_category": failure_category,
    }


def sum_known(rows, field):
    values = [r.get(field) for r in rows]
    return None if None in values else sum(values)


def summarize_arm(
    rows: List[Dict[str, Any]],
    price_in: Optional[float],
    price_out: Optional[float],
) -> Dict[str, Any]:
    n = len(rows)
    if n == 0:
        return {"total_tasks": 0}
    scored = [r for r in rows if not evidence.interrupted(r)]
    completed = len(scored)
    loc_p1 = sum(1 for r in scored if r["local_pass_at_1"])
    loc_fin = sum(1 for r in scored if r["local_pass_final"])
    hid_ok = sum(1 for r in scored if r["hidden_oracle_passed"])
    fp_cnt = sum(1 for r in scored if r["false_positive"])
    oos_cnt = sum(1 for r in rows if r["out_of_scope_violations"])
    bud_cnt = sum(1 for r in rows if r["budget_exhausted"])
    p_tok = sum_known(rows, "prompt_tokens")
    c_tok = sum_known(rows, "completion_tokens")
    t_tok = sum_known(rows, "total_tokens")
    tot_lat = sum(r["latency_ms"] for r in rows)
    avg_steps = sum(r["steps"] for r in rows) / n
    est_cost: Optional[float] = None
    if (price_in is not None and price_out is not None and p_tok is not None and c_tok is not None
            and t_tok == p_tok + c_tok and all(row.get("usage_reported") for row in rows)):
        est_cost = round((p_tok / 1_000_000.0) * price_in + (c_tok / 1_000_000.0) * price_out, 6)

    failures = Counter(r["failure_category"] for r in rows if r["failure_category"])
    step_failure_kinds = Counter()
    for r in rows:
        for h in r.get("history") or []:
            if isinstance(h, dict) and not h.get("proved") and (h.get("status") or h.get("failure_kind")):
                fk = classify_axiom_step_failure(h)
                if fk:
                    step_failure_kinds[fk] += 1
    return {
        "total_tasks": n,
        "interrupted_tasks": n - completed,
        "completed_tasks": completed,
        "local_pass_at_1_count": loc_p1,
        "local_pass_at_1_rate": round(loc_p1 / completed, 4) if completed else None,
        "local_pass_final_count": loc_fin,
        "local_pass_final_rate": round(loc_fin / completed, 4) if completed else None,
        "hidden_oracle_pass_count": hid_ok,
        "hidden_oracle_pass_rate": round(hid_ok / completed, 4) if completed else None,
        "false_positive_count": fp_cnt,
        "false_positive_rate_overall": round(fp_cnt / completed, 4) if completed else None,
        "false_positive_rate_among_local_pass": round(fp_cnt / loc_fin, 4) if loc_fin else None,
        "out_of_scope_violation_count": oos_cnt,
        "out_of_scope_violation_rate": round(oos_cnt / n, 4),
        "budget_exhausted_count": bud_cnt,
        "total_prompt_tokens": p_tok,
        "total_completion_tokens": c_tok,
        "total_tokens": t_tok,
        "avg_tokens_per_task": round(t_tok / n, 1) if t_tok is not None else None,
        "budget_counts": dict(Counter(r.get("budget_status", "unknown") for r in rows)),
        "result_counts": dict(Counter(r.get("result_class", "unknown") for r in rows)),
        "estimated_cost_usd": est_cost,
        "total_calls": sum(r["steps"] for r in rows),
        "strict_submissions": sum_known(rows, "strict_submissions"),
        "duplicate_candidates": sum_known(rows, "duplicate_candidates"),
        "stop_counts": dict(Counter(r["stop_reason"] for r in rows if "stop_reason" in r)),
        "elapsed_ms": round(sum(r.get("elapsed_ms", 0.0) for r in rows), 2),
        "repeated_errors": sum(r.get("repeated_errors", 0) for r in rows),
        "strategy_switches": sum(r.get("strategy_switches", 0) for r in rows),
        "avg_steps": round(avg_steps, 3),
        "avg_latency_ms": round(tot_lat / n, 2),
        "total_latency_ms": round(tot_lat, 2),
        "failure_breakdown": dict(sorted(failures.items())),
        "failure_kind_counts": dict(sorted(step_failure_kinds.items())),
    }


def outcome_rate(summary, metric):
    count = summary[metric + "_count"]
    completed = summary["completed_tasks"]
    return f"{count}/{completed} ({100 * count / completed:.1f}%)" if completed else "unknown"


def render_ab_markdown(report: Dict[str, Any]) -> str:
    lines: List[str] = []
    if not report["is_real_llm"]:
        lines.append(f"> **{DRY_RUN_BANNER}**")
        lines.append("")
    lines.append("# Axiom typed-hole evaluation")
    if report["protocol"] == "ablation":
        lines.append("Offline fixed T04 replay for plumbing checks only. No model-quality or causal claims.")
    if report.get("toolchain_pins"):
        for key, value in report["toolchain_pins"].items():
            lines.append(f"- {key} SHA-256 {value}")
    lines.append("Estimated preflight requests an output limit. Between-step checks use past usage. "
                 "Provider usage can exceed the target. Missing usage is unknown. Mock counts are estimates.")
    lines.append("Axiom holes run sequentially, including T08. The separate offline CAS fixture "
                 "measures submission behavior and gives no Agent speedup measurement.")
    if "joint_ablation" in report.get("mul_div_floor", {}).values():
        lines.append("Joint ablation changes both the mul_div_floor hint and permission to call it. "
                     "Neither effect can be isolated.")
    if report.get("protocol") == "t06":
        lines.append("One observation per arm cannot establish a stable advantage. "
                     "Local first-pass success requires every hole on its first attempt.")
        if not report["is_real_llm"]:
            lines.append("Mock token counts are estimates. No provider requests were sent.")
    lines.append("")
    lines.append(f"- **Timestamp (UTC)**: `{report['timestamp_utc']}`")
    lines.append(f"- **Engine**: `{report['engine']}`")
    lines.append(f"- **Model**: `{report['model']}`")
    lines.append(f"- **Temperature**: `{report['temperature']}`")
    lines.append(f"- **Max Steps**: `{report['max_steps']}`")
    budget_mode = report.get("budget_mode") or "soft-between-steps"
    lines.append(
        f"- **Token target (per task/arm)**: `{report['max_tokens_budget'] or 'unlimited'}` (`{budget_mode}`)"
    )
    ablation = report.get("ablation_controls") or {}
    if any(ablation.values()):
        active = [k for k, v in ablation.items() if v]
        lines.append(f"- **Active Ablation Controls**: `{', '.join(active)}`")
    lines.append(f"- **Arms**: `{', '.join(report['arms'])}`")
    lines.append(f"- **Real LLM Run**: `{report['is_real_llm']}`")
    lines.append("")

    lines.append("## Side-by-Side Arm Comparison")
    lines.append("")
    lines.append(
        "| Arm | Local Pass@1 | Local Pass@Final | **Hidden Oracle Pass** | **False-Positive (FPR)** | Out-of-Scope | Total Tokens | Avg Tokens/Task | Est. Cost (USD) | Avg Steps | Avg Latency |"
    )
    lines.append("| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |")
    for arm in report["arms"]:
        s = report["arm_summaries"][arm]
        total = s["total_tokens"] if s["total_tokens"] is not None else "unknown"
        average = f"{s['avg_tokens_per_task']:.1f}" if s["avg_tokens_per_task"] is not None else "unknown"
        n = s["total_tasks"]
        cost_str = f"${s['estimated_cost_usd']:.4f}" if s["estimated_cost_usd"] is not None else "N/A"
        lines.append(
            f"| `{arm}` | "
            f"{outcome_rate(s, 'local_pass_at_1')} | "
            f"{outcome_rate(s, 'local_pass_final')} | "
            f"**{outcome_rate(s, 'hidden_oracle_pass')}** | "
            f"**{outcome_rate(s, 'false_positive')}** | "
            f"{s['out_of_scope_violation_count']}/{n} | "
            f"{total} | {average} | {cost_str} | "
            f"{s['avg_steps']:.2f} | {s['avg_latency_ms']:.0f} ms |"
        )
    lines.append("")

    for arm in report["arms"]:
        summary = report["arm_summaries"][arm]
        lines.append(f"Scored {summary['completed_tasks']} tasks for {arm}. "
                     f"Interrupted {summary['interrupted_tasks']}. Usage includes all attempted calls.")
        lines.append(f"- {arm} used {summary['total_calls']} calls, {summary['repeated_errors']} repeated errors, "
                     f"{summary['strategy_switches']} strategy switches in {summary['elapsed_ms']} ms. "
                     f"Results {summary['result_counts']}. Budgets {summary['budget_counts']}. "
                     f"mul_div_floor {report['mul_div_floor'][arm]}.")
        if summary["stop_counts"]:
            lines.append(f"  Strict submissions {summary['strict_submissions']}, "
                         f"duplicate candidates {summary['duplicate_candidates']}, stops {summary['stop_counts']}.")
            for r in report["results_by_arm"][arm]:
                lines.append(f"- {r['id']} · {r['feedback_mode']} feedback · {r['repair_calls']} repair calls · "
                             f"{r['prompt_bytes']} prompt bytes total · {r['repair_prompt_bytes']} repair prompt bytes · "
                             f"{r['feedback_bytes']} diagnostic bytes")
        if report["protocol"] == "ablation":
            controls = report["controls_by_arm"][arm]
            for row in report["results_by_arm"][arm]:
                lines.append(f"  Pair {row['pair_id']} · hint {not controls['disable_mul_div_floor_hint']} · "
                             f"allowed {not controls['forbid_mul_div_floor']} · "
                             f"used {row['builtin_used']} · blocked {row['builtin_blocked']}.")
    lines.append("")
    lines.append("## Per-Task Breakdown")
    lines.append("")
    lines.append(
        "| Task | Arm | Local@1 | Local@Final | Hidden Oracle | False Positive | OOS Diff | Steps | Tokens | Source | Budget | Execution | Outcome |"
    )
    lines.append("| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :--- | :--- | :--- | :--- |")
    for arm in report["arms"]:
        for r in report["results_by_arm"][arm]:
            tok_s = r["total_tokens"] if r["total_tokens"] is not None else "unknown"
            oos_s = "0" if not r["out_of_scope_violations"] else str(len(r["out_of_scope_violations"]))
            outcome = r["result_class"]
            lines.append(
                f"| `{r['id']}` | `{arm}` | "
                f"{'yes' if r['local_pass_at_1'] else 'no'} | "
                f"{'yes' if r['local_pass_final'] else 'no'} | "
                f"{'PASS' if r['hidden_oracle_passed'] else 'FAIL'} | "
                f"{'YES' if r['false_positive'] else 'no'} | "
                f"{oos_s} | {r['steps']} | {tok_s} | {r['token_source']} | {r['budget_status']} | {r['execution_mode']} | `{outcome}` |"
            )
    lines.append("")
    return "\n".join(lines)


def run_ab_mode(
    axiom_bin: Path,
    rustc_bin: Path,
    tasks_json_path: Path,
    tasks: List[Dict[str, Any]],
    args: argparse.Namespace,
) -> int:
    engine = (args.engine or "").strip().lower()
    if not engine:
        print("ERROR: `--mode ab` requires `--engine <ollama|openai|anthropic|gemini|openai-compat>`.", file=sys.stderr)
        return 2

    is_mock = engine == "mock"
    if is_mock and not args.dry_run_mock:
        print(
            "ERROR: `--engine mock` is refused by default because mock results are NOT real LLM scores.\n"
            f"Pass `--dry-run-mock` strictly for plumbing checks, or use a real engine: {', '.join(REAL_ENGINES)}.",
            file=sys.stderr,
        )
        return 2
    if not is_mock and engine not in REAL_ENGINES:
        print(f"ERROR: unsupported engine `{engine}`. Choose from: {', '.join(REAL_ENGINES)}.", file=sys.stderr)
        return 2

    arms = [a.strip() for a in args.arms.split(",") if a.strip()]
    for arm in arms:
        if args.mode == "ab" and arm not in VALID_ARMS:
            print(f"ERROR: invalid arm `{arm}`. Valid arms: {', '.join(VALID_ARMS)}.", file=sys.stderr)
            return 2

    args.engine = engine
    if not args.model:
        args.model = DEFAULT_MODELS.get(engine, "unknown")
    # Resolve once so an environment override cannot drift between requests.
    args.base_url = None if is_mock else resolve_endpoint(engine, args.model, args.base_url)

    secrets = collect_active_secrets([args.api_key_env] if args.api_key_env else [])
    api_key = None if is_mock else resolve_api_key(engine, args.api_key_env)
    if api_key and api_key not in secrets:
        secrets.append(api_key)

    if is_mock:
        print("=" * 92)
        print(f"  {DRY_RUN_BANNER}")
        print("=" * 92)

    suite_dir = tasks_json_path.parent
    concrete_tasks = [t for t in tasks if is_concrete_task(t)]
    if not concrete_tasks:
        print("ERROR: no concrete tasks matched the selected filters.", file=sys.stderr)
        return 2

    results_by_arm: Dict[str, List[Dict[str, Any]]] = {arm: [] for arm in arms}
    arm_summaries: Dict[str, Dict[str, Any]] = {}
    controls = {key: getattr(args, key) for key in (
        "disable_v3_context", "disable_mul_div_floor_hint", "forbid_mul_div_floor",
        "disable_repair_hint", "disable_repeat_hints")}
    controls_by_arm = {}
    exit_status = 0

    for arm in arms:
        arm_args = argparse.Namespace(**vars(args))
        if args.mode == "ablation":
            removed, forbidden = evidence.MATRIX[arm]
            arm_args.disable_mul_div_floor_hint = removed
            arm_args.forbid_mul_div_floor = forbidden
            controls_by_arm[arm] = dict(controls, disable_mul_div_floor_hint=removed,
                                        forbid_mul_div_floor=forbidden)
        print(f"\n--- Running Arm: {arm} (engine={engine}, model={args.model}, max_steps={args.max_steps}, budget={args.max_tokens_budget or 'unlimited'}) ---")
        for task in concrete_tasks:
            if arm == "t06-split":
                split = (json.loads((suite_dir / "t06_split_reference.json").read_text(encoding="utf-8"))
                         if is_mock else None)
                task = dict(task, file="tasks/t06_split.ax", holes=split)
            started = time.monotonic()
            if evidence.execution_mode(arm) == "sequential_holes":
                row = run_axiom_hole_arm_task(
                    task=task,
                    suite_dir=suite_dir,
                    axiom_bin=axiom_bin,
                    rustc_bin=rustc_bin,
                    args=arm_args,
                    api_key=api_key,
                    secrets=secrets,
                )
            else:
                row = run_rust_arm_task(
                    arm=arm,
                    task=task,
                    suite_dir=suite_dir,
                    rustc_bin=rustc_bin,
                    args=args,
                    api_key=api_key,
                    secrets=secrets,
                )
            row["arm"] = arm
            if args.round_id:
                row["pair_id"] = hashlib.sha256(json.dumps([task["id"], args.round_id]).encode()).hexdigest()[:20]
                files = get_task_ax_files(suite_dir, task) + [suite_dir / task["hidden_oracle"]]
                task_inputs = [
                    (str(p.relative_to(suite_dir)), hashlib.sha256(p.read_bytes()).hexdigest()) for p in files
                ]
                if is_mock:
                    # A null replay entry selects the current hole's local reference.
                    # Include the effective arm-specific order and answers only in the hash.
                    task_inputs.append(("mock_holes", get_task_holes(task)))
                row["task_digest"] = hashlib.sha256(json.dumps(task_inputs).encode()).hexdigest()
            fields = evidence.observation(row, arm, args.max_tokens_budget, is_mock, row["hidden_oracle_passed"])
            row["total_tokens"] = fields.pop("tokens")
            row.update(fields)
            row["elapsed_ms"] = round((time.monotonic() - started) * 1000, 2)
            results_by_arm[arm].append(row)
            tag = row["result_class"]
            print(
                f"[{tag}] {arm:<14} {task['id']:<26} local={'OK' if row['local_pass_final'] else 'NO'} "
                f"hidden={'OK' if row['hidden_oracle_passed'] else 'NO'} "
                f"steps={row['steps']} tok={row['total_tokens']} source={row['token_source']} "
                f"budget={row['budget_status']} {row['latency_ms']:6.0f}ms"
            )
            if row["failure_category"] in ("cancelled", "toolchain_drift"):
                break
        arm_summaries[arm] = summarize_arm(
            results_by_arm[arm], args.price_input_per_1m, args.price_output_per_1m
        )
        if row["failure_category"] in ("cancelled", "toolchain_drift"):
            exit_status = 130 if row["failure_category"] == "cancelled" else 1
            arms = list(arm_summaries)
            results_by_arm = {key: results_by_arm[key] for key in arms}
            break

    report: Dict[str, Any] = {
        "banner": DRY_RUN_BANNER if is_mock else None,
        "is_real_llm": not is_mock,
        "timestamp_utc": datetime.datetime.now(datetime.timezone.utc).isoformat(),
        "schema_version": 5,
        "feedback_mode": args.feedback_mode,
        "price_input_per_1m": args.price_input_per_1m,
        "price_output_per_1m": args.price_output_per_1m,
        "round_id": args.round_id,
        "repair_policy": "strict-ast-witness4-site-retry1",
        "host_toolchain": getattr(args, "host_toolchain", None),
        "toolchain_pins": args.chain.pins if getattr(args, "chain", None) else None,
        "budget_method": evidence.budget_method(args.budget_mode, args.max_tokens_budget),
        "absolute_token_cap": False,
        "protocol": args.mode,
        "replay": (args.t06_replay if is_mock and args.mode == "t06" else
                   hashlib.sha256(json.dumps(args.replay_candidates).encode()).hexdigest()
                   if args.replay_candidates else None),
        "suite_name": "axiom-v1.3.0-benchmark-hole-eval",
        "axiom_bin": str(axiom_bin),
        "rustc_bin": str(rustc_bin),
        "engine": engine,
        "model": args.model,
        "endpoint_digest": hashlib.sha256(args.base_url.encode()).hexdigest() if args.base_url else None,
        "temperature": args.temperature,
        "max_steps": args.max_steps,
        "max_tokens_budget": args.max_tokens_budget,
        "budget_mode": args.budget_mode,
        "ablation_controls": controls if args.mode != "ablation" else None,
        "controls_by_arm": controls_by_arm,
        "timeout_secs": args.timeout_secs,
        "arms": arms,
        "arm_summaries": arm_summaries,
        "results_by_arm": results_by_arm,
    }
    report["mul_div_floor"] = {arm: evidence.ablation(controls_by_arm.get(arm, controls), arm) for arm in arms}
    redacted_report = redact_obj(report, secrets)

    print("\n" + "=" * 92)
    if is_mock:
        print(f"  {DRY_RUN_BANNER}")
    for arm in arms:
        s = redacted_report["arm_summaries"][arm]
        n = s["total_tasks"]
        print(
            f"Arm {arm:<14} | local={outcome_rate(s, 'local_pass_final')} | "
            f"hidden={outcome_rate(s, 'hidden_oracle_pass')} | interrupted={s['interrupted_tasks']} | "
            f"FP={outcome_rate(s, 'false_positive')} | OOS={s['out_of_scope_violation_count']}/{n} | "
            f"tokens={s['total_tokens']}"
        )
    print("=" * 92)

    if args.out_json:
        out_json = Path(args.out_json)
        out_json.parent.mkdir(parents=True, exist_ok=True)
        out_json.write_text(
            json.dumps(redacted_report, indent=2, ensure_ascii=False) + "\n", encoding="utf-8"
        )
        print(f"Wrote redacted JSON report: {out_json}")

    if args.out_md:
        out_md = Path(args.out_md)
        out_md.parent.mkdir(parents=True, exist_ok=True)
        md_text = redact_text(render_ab_markdown(redacted_report), secrets)
        out_md.write_text(md_text, encoding="utf-8")
        print(f"Wrote redacted Markdown report: {out_md}")

    return exit_status


# ---------------------------------------------------------------------------
# Entrypoint & Argument Parsing
# ---------------------------------------------------------------------------


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Axiom v1.3.0 Typed-Hole Advantage & Fair A/B Evaluation Runner"
    )
    binaries = parser.add_mutually_exclusive_group()
    binaries.add_argument("--axiom-bin", default=None, help="Path to axiom CLI binary.")
    binaries.add_argument("--toolchain-lock", type=Path,
                          help="Use the exact CLI and Z3 pair from mcp_credit_agent/toolchain.py pin.")
    parser.add_argument("--rustc-bin", default=None, help="Path to rustc binary.")
    parser.add_argument(
        "--tasks-json",
        default=str(DEFAULT_TASKS_JSON),
        help="Path to tasks.json manifest (default: examples/benchmark_hole_eval/tasks.json).",
    )
    parser.add_argument(
        "--validate-suite",
        action="store_true",
        help="Run full offline deterministic suite validation (checks a-f; zero LLM calls).",
    )
    parser.add_argument(
        "--max-mutants",
        type=int,
        default=None,
        help="Optional --max-mutants passed to `axiom verify --check-contract-strength`.",
    )
    parser.add_argument(
        "--mode",
        choices=["ab", "t06", "ablation"],
        default=None,
        help="Run budget-matched arms, paired T06, or an offline 2×2 T04 ablation.",
    )
    parser.add_argument(
        "--arms",
        default="rust-monolith,rust-micro,axiom-hole",
        help="Comma-separated arms for `--mode ab` (default: rust-monolith,rust-micro,axiom-hole).",
    )
    parser.add_argument(
        "--engine",
        default=None,
        help="LLM engine: ollama, openai, anthropic, gemini, openai-compat (or mock with --dry-run-mock).",
    )
    parser.add_argument("--model", default=None, help="Model identifier.")
    parser.add_argument("--base-url", default=None, help="Optional custom HTTP/HTTPS base URL.")
    parser.add_argument("--api-key-env", default=None, help="Env var name holding provider API key.")
    parser.add_argument("--proxy", default=None, help="Optional HTTP/HTTPS proxy URL.")
    parser.add_argument("--temperature", type=float, default=0.2, help="Sampling temperature (default: 0.2).")
    parser.add_argument("--max-steps", type=int, help="Steps per hole (ab default 3), or total calls per arm in t06 (default 8).")
    parser.add_argument("--disable-repeat-hints",action="store_true")
    parser.add_argument("--feedback-mode", choices=("full", "compact"), default="full",
                        help="Format Axiom verification feedback on repair requests (default full).")
    parser.add_argument("--round-id", help="Matched round identifier shared across the four settings.")
    parser.add_argument("--replay-candidates", type=Path,
                        help="Offline axiom-hole JSON array. Each call consumes one expression, or null for the reference.")
    parser.add_argument("--t06-replay",choices=["reference","repeat","nested","wrong"],default="reference",
                        help="Offline T06 exercise using local fixtures only.")
    parser.add_argument(
        "--max-tokens-budget",
        type=int,
        default=None,
        help="Optional cumulative token target per task per arm. Actual usage can exceed it.",
    )
    parser.add_argument(
        "--budget-mode",
        choices=["hard-preflight", "soft-between-steps"],
        default="hard-preflight",
        help="Token budget enforcement: `hard-preflight` (default, estimates prompt size and requests a completion limit) or `soft-between-steps` (legacy check after each step).",
    )
    parser.add_argument(
        "--disable-v3-context",
        action="store_true",
        help="Ablation control (axiom-hole): strip doc_comment and restore unpruned helper signatures.",
    )
    parser.add_argument(
        "--disable-mul-div-floor-hint",
        action="store_true",
        help="Ablation control (axiom-hole): omit mul_div_floor syntax hint from system prompt.",
    )
    parser.add_argument(
        "--forbid-mul-div-floor",
        action="store_true",
        help="Ablation control (axiom-hole): reject candidates calling mul_div_floor(...).",
    )
    parser.add_argument(
        "--disable-repair-hint",
        action="store_true",
        help="Ablation control (axiom-hole): omit Repair Hint lines from verification feedback.",
    )
    parser.add_argument("--timeout-secs", type=int, default=90, help="HTTP request timeout in seconds (default: 90).")
    parser.add_argument("--price-input-per-1m", type=float, default=None, help="Optional USD per 1M input tokens.")
    parser.add_argument("--price-output-per-1m", type=float, default=None, help="Optional USD per 1M output tokens.")
    parser.add_argument("--suite", default=None, help="Filter tasks by suite ID (e.g. S1, S2, S5).")
    parser.add_argument(
        "--task",
        default=None,
        help="Filter to a single task ID (or `T09_small_vs_frontier_pack` to expand its member tasks).",
    )
    parser.add_argument("--out-json", default=None, help="Write structured JSON output path.")
    parser.add_argument("--out-md", default=None, help="Write Markdown report output path for ab or t06.")
    parser.add_argument(
        "--dry-run-mock",
        action="store_true",
        help="Explicitly permit `--engine mock` for plumbing checks only (stamps outputs as non-real).",
    )
    return parser


def filter_tasks(all_tasks: List[Dict[str, Any]], suite_filter: Optional[str], task_filter: Optional[str]) -> List[Dict[str, Any]]:
    tasks = list(all_tasks)
    if task_filter:
        tf_low = task_filter.strip().lower()
        matched = [t for t in tasks if t["id"].lower() == tf_low]
        if matched and matched[0].get("kind") == "meta_pareto_pack":
            member_ids = {m.lower() for m in (matched[0].get("member_tasks") or [])}
            return [t for t in all_tasks if t["id"].lower() in member_ids]
        return matched
    if suite_filter:
        sf = suite_filter.strip().upper()
        matched = [t for t in tasks if str(t.get("suite", "")).upper() == sf]
        if len(matched) == 1 and matched[0].get("kind") == "meta_pareto_pack":
            member_ids = {m.lower() for m in (matched[0].get("member_tasks") or [])}
            return [t for t in all_tasks if t["id"].lower() in member_ids]
        return matched
    return tasks


def main(argv: Optional[List[str]] = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)

    if not args.validate_suite and not args.mode:
        parser.error("specify --validate-suite or --mode")
    if args.max_steps is None:
        args.max_steps = 8 if args.mode == "t06" else 3
    for price in (args.price_input_per_1m, args.price_output_per_1m):
        if price is not None and (not math.isfinite(price) or price < 0):
            parser.error("token prices must be finite and nonnegative")
    if args.t06_replay != "reference" and (args.engine != "mock" or args.mode != "t06"):
        parser.error("fixtures require --mode t06 --engine mock --dry-run-mock")
    if args.replay_candidates:
        if (args.mode != "ab" or args.engine != "mock" or not args.dry_run_mock
                or args.arms != "axiom-hole" or not args.task):
            parser.error("candidate scripts require --mode ab --task ID --arms axiom-hole --engine mock --dry-run-mock")
        try:
            script = json.loads(args.replay_candidates.read_text("utf-8-sig"))
        except (ValueError, OSError):
            parser.error("could not read replay JSON")
        if not isinstance(script, list) or not script or any(x is not None and not isinstance(x, str) for x in script):
            parser.error("expected a nonempty JSON array of expressions or null")
        args.replay_candidates = script
    if args.mode == "t06":
        if args.budget_mode != "hard-preflight":
            parser.error("t06 requires hard-preflight")
        if args.max_tokens_budget is None:
            args.max_tokens_budget = 30000
        args.task = "t06_escrow_matrix"
        args.arms = "t06-single,t06-split"
    if args.mode == "ablation":
        if args.engine != "mock" or not args.dry_run_mock or args.validate_suite:
            parser.error("the matrix is offline only and requires --engine mock --dry-run-mock")
        if args.disable_mul_div_floor_hint or args.forbid_mul_div_floor:
            parser.error("the matrix sets both independent controls automatically")
        if args.suite or args.task not in (None, "t04_tiered_prorate"):
            parser.error("the fixed replay targets t04_tiered_prorate")
        args.task = "t04_tiered_prorate"
        args.round_id = args.round_id or "offline-t04-1"
        args.arms = ",".join(evidence.MATRIX)
    if args.max_steps < 1:
        parser.error("--max-steps must be >= 1")
    if args.timeout_secs < 1:
        parser.error("--timeout-secs must be >= 1")
    if args.max_tokens_budget is not None and args.max_tokens_budget < 1:
        parser.error("--max-tokens-budget must be >= 1")

    tasks_json_path = Path(args.tasks_json).resolve()
    manifest, all_tasks = load_manifest(tasks_json_path)
    selected_tasks = filter_tasks(all_tasks, args.suite, args.task)
    if not selected_tasks:
        print("ERROR: no tasks matched the selected filters.", file=sys.stderr)
        return 2
    if args.mode == "ablation":
        args.replay_candidates = matrix_replay(selected_tasks[0]["reference_expr"])

    args.chain = None
    if args.toolchain_lock or args.round_id:
        # The lock reader only needs the standard library. Do not import the MCP SDK.
        sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
        try:
            from mcp_credit_agent.toolchain import Refused, Toolchain, freeze
            if args.toolchain_lock:
                args.chain = Toolchain(args.toolchain_lock)
            else:
                # Freeze observed binaries for this comparison. A supplied lock is never replaced.
                binary = find_axiom_bin(args.axiom_bin)
                rc, output, _, _ = run_cmd([str(binary), "solver-info", "--json"], timeout_secs=30)
                info = json.loads(output)
                if rc or info.get("available") is not True:
                    parser.error("paired runs require an available solver")
                pins = dict(axiom=freeze(binary, "axiom"), solver=freeze(Path(info["path"]), "solver"))
                if pins["solver"]["sha256"] != info.get("sha256"):
                    parser.error("solver digest changed during discovery")
                with tempfile.TemporaryDirectory() as tmp:
                    lock = Path(tmp) / "observed.json"
                    lock.write_text(json.dumps(pins), encoding="utf8")
                    args.chain = Toolchain(lock)
            args.pin_errors = (Refused,)
        except (Refused, OSError, ValueError, KeyError, TypeError) as error:
            parser.error(f"invalid toolchain lock ({error})")
        finally:
            sys.path.pop(0)
    axiom_bin = args.chain.paths["axiom"] if args.chain else find_axiom_bin(args.axiom_bin)
    rustc_bin = find_rustc_bin(args.rustc_bin)
    if args.round_id:
        rc, version, _, _ = run_cmd([str(rustc_bin), "-vV"], timeout_secs=30)
        if rc or not version:
            parser.error("cannot identify the Rust host toolchain")
        args.host_toolchain = hashlib.sha256(version.encode()).hexdigest()

    if args.validate_suite:
        return validate_suite(
            axiom_bin=axiom_bin,
            rustc_bin=rustc_bin,
            tasks_json_path=tasks_json_path,
            manifest=manifest,
            tasks=selected_tasks,
            max_mutants=args.max_mutants,
            out_json=args.out_json,
            chain=args.chain,
        )

    return run_ab_mode(
        axiom_bin=axiom_bin,
        rustc_bin=rustc_bin,
        tasks_json_path=tasks_json_path,
        tasks=selected_tasks,
        args=args,
    )


if __name__ == "__main__":
    raise SystemExit(main())
