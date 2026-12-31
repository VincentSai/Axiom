#!/usr/bin/env python3
"""Fair, budget-matched A/B evaluation harness for examples/benchmark_ab_v13.

Compares two arms under strictly matched controls per task:
  - Rust + local unit tests (`rustc --edition=2021 --test -C debug-assertions=yes`)
  - Axiom + SMT (`axiom verify --strict --json`, then `axiom emit-rust`)

Controls matched across both arms:
  - Identical model, temperature (default 0.0), natural-language spec (`specs/<id>.md`),
    max retry steps (default 3), and cumulative total-token target per task
    (default 12000; stops deterministically before issuing another request once
    cumulative provider-reported tokens reach or exceed the budget).

Supported real LLM providers (stdlib-only HTTP via urllib):
  - `gemini`        : Google `generateContent`, reads `usageMetadata`, sends `x-goog-api-key`
  - `openai`        : OpenAI `chat/completions`, reads `usage`, sends `Authorization: Bearer`
  - `openai-compat` : OpenAI-compatible `chat/completions`, reads `usage`, Bearer auth

After each arm terminates, final outputs are graded independently against
`hidden_acceptance/<id>.rs` (never exposed to either arm). Non-real/mock runs are
refused unless `--dry-run-plumbing` is passed explicitly, in which case all outputs
are stamped `DRY-RUN ONLY — NOT REAL LLM SCORES`.
"""

from __future__ import annotations

import argparse
import dataclasses
import datetime as dt
import json
import os
import re
import shutil
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Any, Callable

PACK_DIR = Path(__file__).resolve().parent
if str(PACK_DIR) not in sys.path:
    sys.path.insert(0, str(PACK_DIR))

from validate_pack import (  # noqa: E402
    compile_and_run_rust_test,
    format_shims,
    locate_axiom_bin,
    run_cmd,
)

DRY_RUN_STAMP = "DRY-RUN ONLY — NOT REAL LLM SCORES"
SUPPORTED_PROVIDERS = ("gemini", "openai", "openai-compat")
DEFAULT_GEMINI_BASE_URL = "https://generativelanguage.googleapis.com"
DEFAULT_OPENAI_BASE_URL = "https://api.openai.com/v1/chat/completions"
MAX_FEEDBACK_CHARS = 6000
MAX_ERROR_BODY_CHARS = 500

AXIOM_SYNTAX_CHEAT_SHEET = """\
Axiom Expression Syntax Cheat Sheet:
- Conditionals: `if cond { a } else { b }` (braces `{ ... }` and `else` are ALWAYS required; NEVER write `if ... then ...` or `cond ? a : b`).
- Pattern matching: `match x { Pat => expr, _ => fallback }` (dot syntax for enum variants: `Enum.Variant(v)`, `Option.Some(v)`, `Option.None`, `Result.Ok(v)`, `Result.Err(e)` or `Ok(v)` / `Err(e)`). `match` takes a SINGLE value (NO tuple matching `match (a, b)` — use nested `match a { ... => match b { ... } }`); do NOT destructure records in `match` (`match v { Type { a, b } => ... }` is invalid — access record fields with dot syntax `v.a`, `v.b`).
- Decimal literals: require `d` suffix (`0.0d`, `100.0d`). NEVER mix `Decimal` with `Float`, and NEVER mix `Decimal` with `Int` in `+`, `-`, `%` (only `*` and `/` allow `Decimal`/`Int` scaling).
- Records: construct `Type { field: val }`; immutable update `{ ...base, field: val }` or `Type { ...base, field: val }` (including aliased `Alias.Type { ...base, field: val }`).
- Blocks: `{ let a = e1; tail_expr }` (no loops, no mutation).
- Lists & quantifiers: `[a, b]`, `len(xs)`, `xs[i]`, `push(xs, v)`, `concat(xs, ys)`, `forall i in start..end { pred }`, `exists i in start..end { pred }`."""

RUST_SYSTEM_PROMPT = """\
You are an expert Rust software engineer.
Output ONLY the complete valid Rust source code for `lib.rs` (preserving all existing type definitions, `pub mod` declarations, and the exact exported function signature).
Do NOT include unit tests, explanations, or commentary outside the code.
Avoid integer overflow and handle all edge cases described in the specification."""

AXIOM_SYSTEM_PROMPT = (
    "You are an expert formal verification coding agent writing pure expressions in the Axiom language.\n"
    "Output ONLY the raw pure Axiom expression to fill the requested hole. "
    "Do NOT wrap with `fn`, do NOT use `return`, do NOT include explanations, markdown code blocks, or extra text.\n\n"
    + AXIOM_SYNTAX_CHEAT_SHEET
)


class HarnessError(RuntimeError):
    """Configuration or provider error in the A/B evaluation harness."""


@dataclasses.dataclass
class LLMUsage:
    prompt_tokens: int
    completion_tokens: int
    total_tokens: int


@dataclasses.dataclass
class LLMResponse:
    text: str
    usage: LLMUsage
    latency_ms: float


@dataclasses.dataclass
class StepRecord:
    step: int
    prompt_tokens: int
    completion_tokens: int
    total_tokens: int
    llm_latency_ms: float
    verify_latency_ms: float
    local_pass: bool
    feedback_summary: str
    candidate_preview: str


@dataclasses.dataclass
class ArmResult:
    task_id: str
    category: str
    is_multifile: bool
    arm: str
    local_pass: bool
    hidden_pass: bool
    false_positive: bool
    steps_used: int
    llm_calls: int
    prompt_tokens: int
    completion_tokens: int
    total_tokens: int
    budget_exhausted: bool
    latency_ms: float
    llm_latency_ms: float
    verify_latency_ms: float
    estimated_cost_usd: float | None
    final_local_summary: str
    final_hidden_summary: str
    steps: list[StepRecord] = dataclasses.field(default_factory=list)


@dataclasses.dataclass
class EvalConfig:
    provider: str
    model: str
    base_url: str | None = None
    api_key_env: str | None = None
    temperature: float = 0.0
    max_steps: int = 3
    max_total_tokens: int = 12000
    timeout_secs: int = 60
    price_in_per_1m: float | None = None
    price_out_per_1m: float | None = None
    dry_run: bool = False
    dry_run_strategy: str = "reference"


def sanitize_secret(text: str, secret: str | None) -> str:
    """Remove any API key occurrence and truncate error text safely."""
    cleaned = text
    if secret:
        cleaned = cleaned.replace(secret, "[REDACTED]")
    cleaned = re.sub(r"\s+", " ", cleaned).strip()
    if len(cleaned) > MAX_ERROR_BODY_CHARS:
        cleaned = cleaned[:MAX_ERROR_BODY_CHARS] + "..."
    return cleaned


def strip_markdown_fences(raw: str) -> str:
    """Remove a single outer triple-backtick markdown fence if present."""
    text = raw.strip()
    match = re.match(r"^```[A-Za-z0-9_+-]*\r?\n(.*?)\r?\n?```$", text, flags=re.DOTALL)
    if match:
        return match.group(1).strip()
    if text.startswith("```") and text.endswith("```") and len(text) >= 6:
        inner = text[3:-3].strip()
        return inner
    return text


def truncate_feedback(text: str, limit: int = MAX_FEEDBACK_CHARS) -> str:
    cleaned = text.strip()
    if len(cleaned) <= limit:
        return cleaned
    head = limit // 2
    tail = limit - head - 40
    return f"{cleaned[:head]}\n... [truncated {len(cleaned) - head - tail} chars] ...\n{cleaned[-tail:]}"


def estimate_cost_usd(
    prompt_tokens: int,
    completion_tokens: int,
    price_in_per_1m: float | None,
    price_out_per_1m: float | None,
) -> float | None:
    if price_in_per_1m is None or price_out_per_1m is None:
        return None
    cost = (prompt_tokens * price_in_per_1m + completion_tokens * price_out_per_1m) / 1_000_000.0
    return round(cost, 8)


def resolve_api_key(provider: str, api_key_env: str | None) -> str | None:
    """Read API key strictly from environment variables (never from CLI args or files)."""
    if api_key_env:
        val = os.environ.get(api_key_env, "").strip()
        if not val:
            raise HarnessError(f"Environment variable `{api_key_env}` is not set or empty.")
        return val

    if provider == "gemini":
        for name in ("GEMINI_API_KEY", "GOOGLE_API_KEY"):
            val = os.environ.get(name, "").strip()
            if val:
                return val
        raise HarnessError(
            "Missing Gemini API key: set GEMINI_API_KEY or GOOGLE_API_KEY (or pass --api-key-env)."
        )

    if provider == "openai":
        val = os.environ.get("OPENAI_API_KEY", "").strip()
        if not val:
            raise HarnessError(
                "Missing OpenAI API key: set OPENAI_API_KEY (or pass --api-key-env)."
            )
        return val

    if provider == "openai-compat":
        val = os.environ.get("OPENAI_API_KEY", "").strip()
        return val or None

    raise HarnessError(f"Unsupported provider `{provider}`.")


def build_gemini_url(base_url: str | None, model: str) -> str:
    raw = (base_url or DEFAULT_GEMINI_BASE_URL).strip()
    if ":generateContent" in raw:
        return raw
    parsed = urllib.parse.urlsplit(raw)
    if parsed.scheme not in ("http", "https") or not parsed.netloc:
        raise HarnessError(f"Invalid Gemini base URL `{raw}`.")
    base = raw.rstrip("/")
    path_trimmed = parsed.path.rstrip("/")
    model_enc = urllib.parse.quote(model, safe="-_.:")
    if path_trimmed.endswith("/v1beta"):
        return f"{base}/models/{model_enc}:generateContent"
    return f"{base}/v1beta/models/{model_enc}:generateContent"


def build_openai_url(provider: str, base_url: str | None) -> str:
    if provider == "openai" and not base_url:
        return DEFAULT_OPENAI_BASE_URL
    raw = (base_url or os.environ.get("OPENAI_BASE_URL") or os.environ.get("AXIOM_LLM_BASE_URL") or "").strip()
    if not raw:
        raise HarnessError(
            f"Provider `{provider}` requires --base-url (or OPENAI_BASE_URL / AXIOM_LLM_BASE_URL)."
        )
    parsed = urllib.parse.urlsplit(raw)
    if parsed.scheme not in ("http", "https") or not parsed.netloc:
        raise HarnessError(f"Invalid OpenAI-compatible base URL `{raw}`.")
    if parsed.query:
        return raw
    base = raw.rstrip("/")
    path_trimmed = parsed.path.rstrip("/")
    if not path_trimmed:
        return f"{base}/v1/chat/completions"
    if path_trimmed.endswith("/v1"):
        return f"{base}/chat/completions"
    return raw


def _require_nonneg_int(val: Any, label: str) -> int:
    if isinstance(val, bool) or not isinstance(val, int) or val < 0:
        raise HarnessError(f"Provider response missing valid integer `{label}`.")
    return val


def parse_gemini_response(payload: dict[str, Any]) -> tuple[str, LLMUsage]:
    """Extract text and real token counts from a Gemini generateContent JSON response."""
    candidates = payload.get("candidates")
    if not isinstance(candidates, list) or not candidates:
        raise HarnessError("Gemini response missing `candidates`.")
    content = candidates[0].get("content") if isinstance(candidates[0], dict) else None
    parts = content.get("parts") if isinstance(content, dict) else None
    if not isinstance(parts, list) or not parts:
        raise HarnessError("Gemini response missing `candidates[0].content.parts`.")

    text_parts = [
        p["text"]
        for p in parts
        if isinstance(p, dict) and isinstance(p.get("text"), str) and p.get("thought") is not True
    ]
    if not text_parts:
        text_parts = [
            p["text"]
            for p in parts
            if isinstance(p, dict) and isinstance(p.get("text"), str)
        ]
    if not text_parts:
        raise HarnessError("Gemini response contains no text parts.")

    meta = payload.get("usageMetadata")
    if not isinstance(meta, dict):
        raise HarnessError("Gemini response missing `usageMetadata` (refusing to fabricate tokens).")

    prompt_tokens = _require_nonneg_int(meta.get("promptTokenCount"), "usageMetadata.promptTokenCount")
    if "candidatesTokenCount" in meta and meta["candidatesTokenCount"] is not None:
        completion_tokens = _require_nonneg_int(
            meta.get("candidatesTokenCount"), "usageMetadata.candidatesTokenCount"
        )
    else:
        completion_tokens = 0
    if "totalTokenCount" in meta and meta["totalTokenCount"] is not None:
        total_tokens = _require_nonneg_int(meta.get("totalTokenCount"), "usageMetadata.totalTokenCount")
    else:
        total_tokens = prompt_tokens + completion_tokens

    return "\n".join(text_parts), LLMUsage(
        prompt_tokens=prompt_tokens,
        completion_tokens=completion_tokens,
        total_tokens=total_tokens,
    )


def parse_openai_response(payload: dict[str, Any]) -> tuple[str, LLMUsage]:
    """Extract text and real token counts from an OpenAI-compatible chat/completions response."""
    choices = payload.get("choices")
    if not isinstance(choices, list) or not choices:
        raise HarnessError("OpenAI-compatible response missing `choices`.")
    message = choices[0].get("message") if isinstance(choices[0], dict) else None
    raw_content = message.get("content") if isinstance(message, dict) else None
    if isinstance(raw_content, str):
        text = raw_content
    elif isinstance(raw_content, list):
        blocks = [
            b["text"]
            for b in raw_content
            if isinstance(b, dict) and isinstance(b.get("text"), str)
        ]
        if not blocks:
            raise HarnessError("OpenAI-compatible response `message.content` has no text blocks.")
        text = "\n".join(blocks)
    else:
        raise HarnessError("OpenAI-compatible response missing `choices[0].message.content`.")

    usage = payload.get("usage")
    if not isinstance(usage, dict):
        raise HarnessError("OpenAI-compatible response missing `usage` (refusing to fabricate tokens).")

    prompt_tokens = _require_nonneg_int(usage.get("prompt_tokens"), "usage.prompt_tokens")
    completion_tokens = _require_nonneg_int(usage.get("completion_tokens"), "usage.completion_tokens")
    if "total_tokens" in usage and usage["total_tokens"] is not None:
        total_tokens = _require_nonneg_int(usage.get("total_tokens"), "usage.total_tokens")
    else:
        total_tokens = prompt_tokens + completion_tokens

    return text, LLMUsage(
        prompt_tokens=prompt_tokens,
        completion_tokens=completion_tokens,
        total_tokens=total_tokens,
    )


class ProviderClient:
    """Stdlib-only HTTP client for Gemini and OpenAI-compatible endpoints."""

    def __init__(self, config: EvalConfig, api_key: str | None) -> None:
        self.config = config
        self.api_key = api_key
        if config.provider == "gemini":
            self.endpoint = build_gemini_url(config.base_url, config.model)
        elif config.provider in ("openai", "openai-compat"):
            self.endpoint = build_openai_url(config.provider, config.base_url)
        else:
            raise HarnessError(f"Unsupported real provider `{config.provider}`.")

    def _build_request(self, system_prompt: str, user_prompt: str) -> urllib.request.Request:
        headers = {"Content-Type": "application/json"}
        if self.config.provider == "gemini":
            if self.api_key:
                headers["x-goog-api-key"] = self.api_key
            body: dict[str, Any] = {
                "systemInstruction": {"parts": [{"text": system_prompt}]},
                "contents": [{"role": "user", "parts": [{"text": user_prompt}]}],
                "generationConfig": {"temperature": self.config.temperature},
            }
        else:
            if self.api_key:
                headers["Authorization"] = f"Bearer {self.api_key}"
            body = {
                "model": self.config.model,
                "messages": [
                    {"role": "system", "content": system_prompt},
                    {"role": "user", "content": user_prompt},
                ],
                "temperature": self.config.temperature,
            }
        data = json.dumps(body).encode("utf-8")
        return urllib.request.Request(self.endpoint, data=data, headers=headers, method="POST")

    def complete(self, system_prompt: str, user_prompt: str) -> LLMResponse:
        req = self._build_request(system_prompt, user_prompt)
        t0 = time.perf_counter()
        try:
            with urllib.request.urlopen(req, timeout=self.config.timeout_secs) as resp:
                raw_bytes = resp.read()
        except urllib.error.HTTPError as exc:
            err_body = exc.read().decode("utf-8", errors="replace")
            safe = sanitize_secret(err_body, self.api_key)
            raise HarnessError(
                f"Provider `{self.config.provider}` returned HTTP {exc.code}: {safe}"
            ) from None
        except urllib.error.URLError as exc:
            safe = sanitize_secret(str(exc.reason), self.api_key)
            raise HarnessError(
                f"Provider `{self.config.provider}` request failed: {safe}"
            ) from None
        latency_ms = (time.perf_counter() - t0) * 1000.0

        try:
            payload = json.loads(raw_bytes.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError) as exc:
            safe = sanitize_secret(str(exc), self.api_key)
            raise HarnessError(
                f"Provider `{self.config.provider}` returned malformed JSON: {safe}"
            ) from None

        if not isinstance(payload, dict):
            raise HarnessError(f"Provider `{self.config.provider}` returned non-object JSON.")

        if self.config.provider == "gemini":
            text, usage = parse_gemini_response(payload)
        else:
            text, usage = parse_openai_response(payload)

        return LLMResponse(text=text, usage=usage, latency_ms=latency_ms)


def build_rust_user_prompt(
    task: dict[str, Any],
    pack_dir: Path,
    prev_candidate: str | None = None,
    prev_feedback: str | None = None,
) -> str:
    spec_text = (pack_dir / task["spec_file"]).read_text(encoding="utf-8")
    template_text = (pack_dir / task["rust_template"]).read_text(encoding="utf-8")
    local_tests_text = (pack_dir / task["rust_local_tests"]).read_text(encoding="utf-8")

    sections = [
        f"# Task: {task['id']}",
        f"## Specification\n{spec_text.strip()}",
        f"## Template `lib.rs`\n```rust\n{template_text.strip()}\n```",
    ]
    for sf in task.get("rust_support_files", []):
        sf_path = pack_dir / sf
        sections.append(
            f"## Support Module `{sf_path.name}` (read-only)\n```rust\n{sf_path.read_text(encoding='utf-8').strip()}\n```"
        )
    sections.append(
        f"## Local Unit Tests `local_tests.rs`\n```rust\n{local_tests_text.strip()}\n```"
    )
    sections.append(
        f"## Deliverable\nReturn the complete `lib.rs` implementing `{task['exported_signature_rust']}`."
    )
    if prev_candidate is not None and prev_feedback is not None:
        sections.append(
            f"## Previous Attempt `lib.rs`\n```rust\n{prev_candidate.strip()}\n```"
        )
        sections.append(
            f"## Rust Compiler / Local Test Feedback\n```\n{truncate_feedback(prev_feedback)}\n```\n"
            "Fix all reported errors and return the complete updated `lib.rs`."
        )
    return "\n\n".join(sections)


def build_axiom_user_prompt(
    task: dict[str, Any],
    pack_dir: Path,
    prev_candidate: str | None = None,
    prev_feedback: str | None = None,
) -> str:
    spec_text = (pack_dir / task["spec_file"]).read_text(encoding="utf-8")
    entry_text = (pack_dir / task["axiom_entry"]).read_text(encoding="utf-8")

    sections = [
        f"# Task: {task['id']}",
        f"## Specification\n{spec_text.strip()}",
        f"## Entry Axiom Module `main.ax`\n```axiom\n{entry_text.strip()}\n```",
    ]
    for sf in task.get("axiom_support_files", []):
        sf_path = pack_dir / sf
        sections.append(
            f"## Imported Support Module `{sf_path.name}` (read-only)\n```axiom\n{sf_path.read_text(encoding='utf-8').strip()}\n```"
        )
    sections.append(
        f"## Deliverable\nReturn ONLY the pure Axiom expression to replace `?{task['axiom_hole_id']}` "
        f"in `{task['exported_signature_axiom']}`."
    )
    if prev_candidate is not None and prev_feedback is not None:
        sections.append(
            f"## Previous Attempt Expression\n```axiom\n{prev_candidate.strip()}\n```"
        )
        sections.append(
            f"## Axiom Verification / SMT Feedback\n```\n{truncate_feedback(prev_feedback)}\n```\n"
            "Fix the expression to satisfy every contract and obligation. Output ONLY the raw Axiom expression."
        )
    return "\n\n".join(sections)


def format_axiom_verify_feedback(stdout: str, stderr: str, returncode: int) -> str:
    """Format `axiom verify --strict --json` diagnostics including obligations."""
    text = stdout.strip()
    if text:
        try:
            data = json.loads(text)
            if isinstance(data, list):
                lines: list[str] = []
                for item in data:
                    if not isinstance(item, dict):
                        continue
                    status = item.get("status", "Unknown")
                    fn_name = item.get("function_name", "<module>")
                    lines.append(f"[{status}] function `{fn_name}`")
                    if item.get("violated_clause"):
                        lines.append(f"  violated_clause: {item['violated_clause']}")
                    if item.get("counter_example"):
                        lines.append(f"  counter_example: {json.dumps(item['counter_example'])}")
                    if item.get("diagnosis"):
                        lines.append(f"  diagnosis: {item['diagnosis']}")
                    if item.get("suggested_action"):
                        lines.append(f"  suggested_action: {item['suggested_action']}")
                    obligations = item.get("obligations")
                    if isinstance(obligations, list):
                        failed = [
                            ob for ob in obligations
                            if isinstance(ob, dict) and ob.get("outcome") != "Proved"
                        ]
                        if failed:
                            lines.append("  failed_obligations:")
                            for ob in failed[:10]:
                                lines.append(
                                    f"    - {ob.get('id', '?')} ({ob.get('description', '')}): "
                                    f"{json.dumps(ob.get('outcome'))}"
                                )
                            if len(failed) > 10:
                                lines.append(f"    ... (+{len(failed) - 10} more obligations)")
                if lines:
                    return "\n".join(lines)
        except json.JSONDecodeError:
            pass
    combined = "\n".join(part for part in (text, stderr.strip()) if part)
    return combined or f"axiom verify failed with exit code {returncode}"


def grade_rust_candidate(
    task: dict[str, Any],
    candidate_src: str,
    pack_dir: Path,
    test_file: Path,
    tmp_dir: Path,
    label: str,
) -> tuple[bool, str]:
    crate_dir = tmp_dir / f"{label}_src"
    crate_dir.mkdir(parents=True, exist_ok=True)
    lib_path = crate_dir / "lib.rs"
    lib_path.write_text(candidate_src, encoding="utf-8")
    rs_support = [pack_dir / p for p in task.get("rust_support_files", [])]
    return compile_and_run_rust_test(lib_path, rs_support, test_file, "", tmp_dir, label)


def patch_axiom_entry(
    task: dict[str, Any],
    expr: str,
    pack_dir: Path,
    patch_dir: Path,
) -> Path:
    patch_dir.mkdir(parents=True, exist_ok=True)
    ax_entry = pack_dir / task["axiom_entry"]
    for sf in task.get("axiom_support_files", []):
        src = pack_dir / sf
        shutil.copy2(src, patch_dir / src.name)
    entry_src = ax_entry.read_text(encoding="utf-8")
    hole_token = f"?{task['axiom_hole_id']}"
    if hole_token not in entry_src:
        raise HarnessError(f"Hole token `{hole_token}` missing in `{ax_entry}`.")
    patched_entry = patch_dir / ax_entry.name
    patched_entry.write_text(entry_src.replace(hole_token, expr, 1), encoding="utf-8")
    return patched_entry


def verify_axiom_candidate(
    task: dict[str, Any],
    candidate_expr: str,
    pack_dir: Path,
    axiom_bin: Path,
    patch_dir: Path,
) -> tuple[bool, str, Path]:
    patched_entry = patch_axiom_entry(task, candidate_expr, pack_dir, patch_dir)
    res = run_cmd([str(axiom_bin), "verify", "--strict", "--json", str(patched_entry)])
    if res.returncode == 0:
        return True, "Proved (axiom verify --strict)", patched_entry
    return False, format_axiom_verify_feedback(res.stdout, res.stderr, res.returncode), patched_entry


def grade_axiom_hidden(
    task: dict[str, Any],
    patched_entry: Path | None,
    verified_strict: bool,
    pack_dir: Path,
    axiom_bin: Path,
    tmp_dir: Path,
) -> tuple[bool, str]:
    """Emit Rust without --unsafe-unverified and grade against hidden_acceptance/<id>.rs."""
    if not verified_strict or patched_entry is None or not patched_entry.is_file():
        return False, "skipped: Axiom candidate did not pass strict verification"

    tmp_dir.mkdir(parents=True, exist_ok=True)
    emitted_rs = tmp_dir / "axiom_emitted.rs"
    emit_res = run_cmd([str(axiom_bin), "emit-rust", str(patched_entry), "-o", str(emitted_rs)])
    if emit_res.returncode != 0 or not emitted_rs.is_file():
        err = (emit_res.stderr.strip() or emit_res.stdout.strip() or f"rc={emit_res.returncode}")
        return False, f"axiom emit-rust failed: {truncate_feedback(err, 800)}"

    shim_code = format_shims(task.get("axiom_module_shims", []))
    rs_hidden = pack_dir / task["hidden_acceptance_rs"]
    return compile_and_run_rust_test(emitted_rs, [], rs_hidden, shim_code, tmp_dir, "axiom_hidden")


CompletionFn = Callable[[str, str, str, int], LLMResponse]


def run_rust_arm(
    task: dict[str, Any],
    pack_dir: Path,
    config: EvalConfig,
    complete_fn: CompletionFn,
    tmp_dir: Path,
) -> ArmResult:
    arm_t0 = time.perf_counter()
    local_tests = pack_dir / task["rust_local_tests"]
    hidden_tests = pack_dir / task["hidden_acceptance_rs"]

    prompt_tokens = 0
    completion_tokens = 0
    total_tokens = 0
    llm_calls = 0
    llm_latency_ms = 0.0
    verify_latency_ms = 0.0
    budget_exhausted = False
    local_pass = False
    last_candidate: str | None = None
    last_feedback: str | None = None
    final_local_summary = "no candidate produced"
    steps: list[StepRecord] = []

    for step in range(config.max_steps):
        if total_tokens >= config.max_total_tokens:
            budget_exhausted = True
            break

        user_prompt = build_rust_user_prompt(task, pack_dir, last_candidate, last_feedback)
        resp = complete_fn("rust", RUST_SYSTEM_PROMPT, user_prompt, step)
        llm_calls += 1
        llm_latency_ms += resp.latency_ms
        prompt_tokens += resp.usage.prompt_tokens
        completion_tokens += resp.usage.completion_tokens
        total_tokens += resp.usage.total_tokens

        candidate = strip_markdown_fences(resp.text)
        last_candidate = candidate

        vt0 = time.perf_counter()
        ok, feedback = grade_rust_candidate(
            task, candidate, pack_dir, local_tests, tmp_dir, f"rust_local_s{step}"
        )
        v_ms = (time.perf_counter() - vt0) * 1000.0
        verify_latency_ms += v_ms

        local_pass = ok
        last_feedback = feedback
        final_local_summary = feedback if ok else feedback.splitlines()[0]
        steps.append(
            StepRecord(
                step=step,
                prompt_tokens=resp.usage.prompt_tokens,
                completion_tokens=resp.usage.completion_tokens,
                total_tokens=resp.usage.total_tokens,
                llm_latency_ms=round(resp.latency_ms, 1),
                verify_latency_ms=round(v_ms, 1),
                local_pass=ok,
                feedback_summary=truncate_feedback(feedback, 400),
                candidate_preview=candidate[:160],
            )
        )
        if ok:
            break
        if total_tokens >= config.max_total_tokens:
            budget_exhausted = True
            break

    if last_candidate is not None:
        ht0 = time.perf_counter()
        hidden_pass, hidden_summary = grade_rust_candidate(
            task, last_candidate, pack_dir, hidden_tests, tmp_dir, "rust_hidden"
        )
        verify_latency_ms += (time.perf_counter() - ht0) * 1000.0
    else:
        hidden_pass = False
        hidden_summary = "skipped: no Rust candidate produced"

    total_ms = (time.perf_counter() - arm_t0) * 1000.0
    return ArmResult(
        task_id=task["id"],
        category=task["category"],
        is_multifile=bool(task.get("is_multifile", False)),
        arm="rust",
        local_pass=local_pass,
        hidden_pass=hidden_pass,
        false_positive=bool(local_pass and not hidden_pass),
        steps_used=len(steps),
        llm_calls=llm_calls,
        prompt_tokens=prompt_tokens,
        completion_tokens=completion_tokens,
        total_tokens=total_tokens,
        budget_exhausted=budget_exhausted,
        latency_ms=round(total_ms, 1),
        llm_latency_ms=round(llm_latency_ms, 1),
        verify_latency_ms=round(verify_latency_ms, 1),
        estimated_cost_usd=estimate_cost_usd(
            prompt_tokens, completion_tokens, config.price_in_per_1m, config.price_out_per_1m
        ),
        final_local_summary=truncate_feedback(final_local_summary, 400),
        final_hidden_summary=truncate_feedback(hidden_summary, 400),
        steps=steps,
    )


def run_axiom_arm(
    task: dict[str, Any],
    pack_dir: Path,
    axiom_bin: Path,
    config: EvalConfig,
    complete_fn: CompletionFn,
    tmp_dir: Path,
) -> ArmResult:
    arm_t0 = time.perf_counter()
    prompt_tokens = 0
    completion_tokens = 0
    total_tokens = 0
    llm_calls = 0
    llm_latency_ms = 0.0
    verify_latency_ms = 0.0
    budget_exhausted = False
    local_pass = False
    last_candidate: str | None = None
    last_feedback: str | None = None
    last_patched: Path | None = None
    final_local_summary = "no candidate produced"
    steps: list[StepRecord] = []

    for step in range(config.max_steps):
        if total_tokens >= config.max_total_tokens:
            budget_exhausted = True
            break

        user_prompt = build_axiom_user_prompt(task, pack_dir, last_candidate, last_feedback)
        resp = complete_fn("axiom", AXIOM_SYSTEM_PROMPT, user_prompt, step)
        llm_calls += 1
        llm_latency_ms += resp.latency_ms
        prompt_tokens += resp.usage.prompt_tokens
        completion_tokens += resp.usage.completion_tokens
        total_tokens += resp.usage.total_tokens

        candidate = strip_markdown_fences(resp.text)
        last_candidate = candidate

        vt0 = time.perf_counter()
        patch_dir = tmp_dir / f"axiom_patch_s{step}"
        ok, feedback, patched = verify_axiom_candidate(
            task, candidate, pack_dir, axiom_bin, patch_dir
        )
        v_ms = (time.perf_counter() - vt0) * 1000.0
        verify_latency_ms += v_ms

        local_pass = ok
        last_feedback = feedback
        last_patched = patched
        final_local_summary = feedback if ok else feedback.splitlines()[0]
        steps.append(
            StepRecord(
                step=step,
                prompt_tokens=resp.usage.prompt_tokens,
                completion_tokens=resp.usage.completion_tokens,
                total_tokens=resp.usage.total_tokens,
                llm_latency_ms=round(resp.latency_ms, 1),
                verify_latency_ms=round(v_ms, 1),
                local_pass=ok,
                feedback_summary=truncate_feedback(feedback, 400),
                candidate_preview=candidate[:160],
            )
        )
        if ok:
            break
        if total_tokens >= config.max_total_tokens:
            budget_exhausted = True
            break

    ht0 = time.perf_counter()
    hidden_pass, hidden_summary = grade_axiom_hidden(
        task, last_patched, local_pass, pack_dir, axiom_bin, tmp_dir / "axiom_hidden_work"
    )
    verify_latency_ms += (time.perf_counter() - ht0) * 1000.0

    total_ms = (time.perf_counter() - arm_t0) * 1000.0
    return ArmResult(
        task_id=task["id"],
        category=task["category"],
        is_multifile=bool(task.get("is_multifile", False)),
        arm="axiom",
        local_pass=local_pass,
        hidden_pass=hidden_pass,
        false_positive=bool(local_pass and not hidden_pass),
        steps_used=len(steps),
        llm_calls=llm_calls,
        prompt_tokens=prompt_tokens,
        completion_tokens=completion_tokens,
        total_tokens=total_tokens,
        budget_exhausted=budget_exhausted,
        latency_ms=round(total_ms, 1),
        llm_latency_ms=round(llm_latency_ms, 1),
        verify_latency_ms=round(verify_latency_ms, 1),
        estimated_cost_usd=estimate_cost_usd(
            prompt_tokens, completion_tokens, config.price_in_per_1m, config.price_out_per_1m
        ),
        final_local_summary=truncate_feedback(final_local_summary, 400),
        final_hidden_summary=truncate_feedback(hidden_summary, 400),
        steps=steps,
    )


def make_dry_run_completer(
    task: dict[str, Any], pack_dir: Path, strategy: str
) -> CompletionFn:
    """Deterministic local plumbing completer (ZERO fabricated token counts)."""

    def _complete(arm: str, _system: str, _user: str, step: int) -> LLMResponse:
        if strategy == "buggy":
            if arm == "rust":
                src = (pack_dir / task["rust_template"]).read_text(encoding="utf-8")
                text = src
            else:
                text = "invalid_syntax_hole_expr("
        else:
            if arm == "rust":
                text = (pack_dir / task["reference_rust"]).read_text(encoding="utf-8")
            else:
                text = (pack_dir / task["reference_axiom_expr"]).read_text(encoding="utf-8").strip()
        return LLMResponse(
            text=text,
            usage=LLMUsage(prompt_tokens=0, completion_tokens=0, total_tokens=0),
            latency_ms=0.0,
        )

    return _complete


def summarize_arm(results: list[ArmResult], config: EvalConfig) -> dict[str, Any]:
    n = len(results)
    if n == 0:
        return {
            "tasks_total": 0,
            "local_pass_count": 0,
            "local_pass_rate": 0.0,
            "hidden_pass_count": 0,
            "hidden_pass_rate": 0.0,
            "false_positive_count": 0,
            "false_positive_rate": 0.0,
            "false_positive_of_local_pass": 0.0,
            "prompt_tokens_total": 0,
            "completion_tokens_total": 0,
            "total_tokens_total": 0,
            "avg_tokens_per_task": 0.0,
            "budget_exhausted_count": 0,
            "total_latency_ms": 0.0,
            "avg_latency_ms": 0.0,
            "avg_steps_used": 0.0,
            "estimated_cost_usd_total": None,
        }

    local_pass_count = sum(1 for r in results if r.local_pass)
    hidden_pass_count = sum(1 for r in results if r.hidden_pass)
    fp_count = sum(1 for r in results if r.false_positive)
    p_tok = sum(r.prompt_tokens for r in results)
    c_tok = sum(r.completion_tokens for r in results)
    t_tok = sum(r.total_tokens for r in results)
    tot_lat = sum(r.latency_ms for r in results)
    tot_steps = sum(r.steps_used for r in results)
    budget_ex = sum(1 for r in results if r.budget_exhausted)

    return {
        "tasks_total": n,
        "local_pass_count": local_pass_count,
        "local_pass_rate": round(local_pass_count / n, 4),
        "hidden_pass_count": hidden_pass_count,
        "hidden_pass_rate": round(hidden_pass_count / n, 4),
        "false_positive_count": fp_count,
        "false_positive_rate": round(fp_count / n, 4),
        "false_positive_of_local_pass": round(
            fp_count / local_pass_count, 4
        ) if local_pass_count else 0.0,
        "prompt_tokens_total": p_tok,
        "completion_tokens_total": c_tok,
        "total_tokens_total": t_tok,
        "avg_tokens_per_task": round(t_tok / n, 1),
        "budget_exhausted_count": budget_ex,
        "total_latency_ms": round(tot_lat, 1),
        "avg_latency_ms": round(tot_lat / n, 1),
        "avg_steps_used": round(tot_steps / n, 2),
        "estimated_cost_usd_total": estimate_cost_usd(
            p_tok, c_tok, config.price_in_per_1m, config.price_out_per_1m
        ),
    }


def _fmt_usd(val: float | None) -> str:
    if val is None:
        return "N/A"
    return f"${val:.6f} (est.)"


def _fmt_pct(val: float) -> str:
    return f"{val * 100.0:.1f}%"


def render_markdown_report(report: dict[str, Any]) -> str:
    cfg = report["config"]
    rs = report["summary"]["rust"]
    ax = report["summary"]["axiom"]

    lines: list[str] = []
    if report["dry_run"]:
        lines.append(f"> **{DRY_RUN_STAMP}**")
        lines.append("")

    lines.extend([
        "# Axiom v1.3.0 Fair Budget-Matched A/B Evaluation Report",
        "",
        f"- **Mode**: `{report['mode']}`",
        f"- **Provider / Model**: `{cfg['provider']}` / `{cfg['model']}`",
        f"- **Temperature**: `{cfg['temperature']}`",
        f"- **Max Steps / Task**: `{cfg['max_steps']}`",
        f"- **Token target checked between requests / Task / Arm**: `{cfg['max_total_tokens']}` total tokens",
        f"- **Pricing (per 1M in/out)**: "
        + (
            f"`${cfg['price_in_per_1m']}` / `${cfg['price_out_per_1m']}` (estimate only)"
            if cfg["price_in_per_1m"] is not None and cfg["price_out_per_1m"] is not None
            else "`N/A` (unset)"
        ),
        "",
        "## Side-by-Side Summary",
        "",
        "| Metric | Rust + Local Tests | Axiom + SMT |",
        "| :--- | ---: | ---: |",
        f"| Tasks Evaluated | {rs['tasks_total']} | {ax['tasks_total']} |",
        f"| Local Pass Rate | {rs['local_pass_count']}/{rs['tasks_total']} ({_fmt_pct(rs['local_pass_rate'])}) | {ax['local_pass_count']}/{ax['tasks_total']} ({_fmt_pct(ax['local_pass_rate'])}) |",
        f"| Hidden Business Acceptance | {rs['hidden_pass_count']}/{rs['tasks_total']} ({_fmt_pct(rs['hidden_pass_rate'])}) | {ax['hidden_pass_count']}/{ax['tasks_total']} ({_fmt_pct(ax['hidden_pass_rate'])}) |",
        f"| False Positives (local pass, hidden fail) | {rs['false_positive_count']} ({_fmt_pct(rs['false_positive_rate'])}) | {ax['false_positive_count']} ({_fmt_pct(ax['false_positive_rate'])}) |",
        f"| Prompt Tokens | {rs['prompt_tokens_total']} | {ax['prompt_tokens_total']} |",
        f"| Completion Tokens | {rs['completion_tokens_total']} | {ax['completion_tokens_total']} |",
        f"| Total Tokens | {rs['total_tokens_total']} | {ax['total_tokens_total']} |",
        f"| Avg Tokens / Task | {rs['avg_tokens_per_task']} | {ax['avg_tokens_per_task']} |",
        f"| Budget Exhausted Tasks | {rs['budget_exhausted_count']} | {ax['budget_exhausted_count']} |",
        f"| Avg Steps Used | {rs['avg_steps_used']} | {ax['avg_steps_used']} |",
        f"| Total Latency (ms) | {rs['total_latency_ms']} | {ax['total_latency_ms']} |",
        f"| Estimated Cost (USD) | {_fmt_usd(rs['estimated_cost_usd_total'])} | {_fmt_usd(ax['estimated_cost_usd_total'])} |",
        "",
        "## Per-Task Breakdown",
        "",
        "| Task | Rust Local | Rust Hidden | Rust FP | Rust Tok (Steps) | Rust ms | Axiom Local | Axiom Hidden | Axiom FP | Axiom Tok (Steps) | Axiom ms |",
        "| :--- | :---: | :---: | :---: | ---: | ---: | :---: | :---: | :---: | ---: | ---: |",
    ])

    by_task: dict[str, dict[str, dict[str, Any]]] = {}
    for rec in report["results"]:
        by_task.setdefault(rec["task_id"], {})[rec["arm"]] = rec

    for tid in sorted(by_task):
        pair = by_task[tid]
        r = pair.get("rust", {})
        a = pair.get("axiom", {})
        r_tok = f"{r.get('total_tokens', 0)} ({r.get('steps_used', 0)})" + ("*" if r.get("budget_exhausted") else "")
        a_tok = f"{a.get('total_tokens', 0)} ({a.get('steps_used', 0)})" + ("*" if a.get("budget_exhausted") else "")
        lines.append(
            f"| `{tid}` "
            f"| {'PASS' if r.get('local_pass') else 'FAIL'} "
            f"| {'PASS' if r.get('hidden_pass') else 'FAIL'} "
            f"| {'**YES**' if r.get('false_positive') else 'no'} "
            f"| {r_tok} | {r.get('latency_ms', 0.0)} "
            f"| {'PASS' if a.get('local_pass') else 'FAIL'} "
            f"| {'PASS' if a.get('hidden_pass') else 'FAIL'} "
            f"| {'**YES**' if a.get('false_positive') else 'no'} "
            f"| {a_tok} | {a.get('latency_ms', 0.0)} |"
        )

    lines.extend([
        "",
        "`*` marks a budget stop. A request in flight can exceed the token target.",
    ])
    return "\n".join(lines) + "\n"


def evaluate_tasks(
    tasks: list[dict[str, Any]],
    pack_dir: Path,
    axiom_bin: Path,
    config: EvalConfig,
    completer_factory: Callable[[dict[str, Any]], CompletionFn],
) -> dict[str, Any]:
    results: list[ArmResult] = []
    with tempfile.TemporaryDirectory(prefix="axiom_ab_run_") as td:
        tmp_root = Path(td)
        for task in tasks:
            tid = task["id"]
            complete_fn = completer_factory(task)
            rust_res = run_rust_arm(task, pack_dir, config, complete_fn, tmp_root / tid / "rust")
            axiom_res = run_axiom_arm(
                task, pack_dir, axiom_bin, config, complete_fn, tmp_root / tid / "axiom"
            )
            results.append(rust_res)
            results.append(axiom_res)

    rust_results = [r for r in results if r.arm == "rust"]
    axiom_results = [r for r in results if r.arm == "axiom"]

    rustc_ver_res = run_cmd(["rustc", "--version"])
    rustc_ver = rustc_ver_res.stdout.strip() if rustc_ver_res.returncode == 0 else "unknown"

    return {
        "schema_version": "1.0.0",
        "dry_run": config.dry_run,
        "mode": DRY_RUN_STAMP if config.dry_run else "real-llm-eval",
        "timestamp_utc": dt.datetime.now(dt.timezone.utc).isoformat(),
        "config": {
            "provider": config.provider,
            "model": config.model,
            "base_url": config.base_url,
            "temperature": config.temperature,
            "max_steps": config.max_steps,
            "max_total_tokens": config.max_total_tokens,
            "budget_method": "between_steps",
            "absolute_token_cap": False,
            "timeout_secs": config.timeout_secs,
            "price_in_per_1m": config.price_in_per_1m,
            "price_out_per_1m": config.price_out_per_1m,
            "dry_run_strategy": config.dry_run_strategy if config.dry_run else None,
            "axiom_bin": str(axiom_bin),
            "rustc_version": rustc_ver,
        },
        "summary": {
            "rust": summarize_arm(rust_results, config),
            "axiom": summarize_arm(axiom_results, config),
        },
        "results": [dataclasses.asdict(r) for r in results],
    }


def build_arg_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Fair budget-matched A/B evaluation harness (Rust + tests vs. Axiom + SMT)."
    )
    parser.add_argument(
        "--provider",
        default=None,
        help="Real LLM provider: gemini, openai, or openai-compat (mock/fake runs refused without --dry-run-plumbing).",
    )
    parser.add_argument("--model", default=None, help="Exact model identifier shared by both arms.")
    parser.add_argument("--base-url", default=None, help="Optional endpoint base URL override.")
    parser.add_argument(
        "--api-key-env",
        default=None,
        help="Environment variable name holding the provider API key (never pass raw keys).",
    )
    parser.add_argument("--temperature", type=float, default=0.0, help="Shared sampling temperature (default: 0.0).")
    parser.add_argument("--max-steps", type=int, default=3, help="Shared max retry steps per task (default: 3).")
    parser.add_argument(
        "--max-total-tokens",
        type=int,
        default=12000,
        help="Cumulative token target checked between requests per task and arm (default: 12000).",
    )
    parser.add_argument("--timeout-secs", type=int, default=60, help="Per-request HTTP timeout in seconds.")
    parser.add_argument(
        "--price-in-per-1m",
        type=float,
        default=None,
        help="Optional input token price (USD per 1M tokens) for estimated cost reporting.",
    )
    parser.add_argument(
        "--price-out-per-1m",
        type=float,
        default=None,
        help="Optional output token price (USD per 1M tokens) for estimated cost reporting.",
    )
    parser.add_argument("--task", action="append", dest="tasks", help="Task ID(s) to evaluate (repeatable; default: all).")
    parser.add_argument("--axiom-bin", default=None, help="Path to axiom CLI binary.")
    parser.add_argument("--out-json", default=None, help="Optional path to write structured JSON results.")
    parser.add_argument("--out-md", default=None, help="Optional path to write side-by-side Markdown report.")
    parser.add_argument(
        "--dry-run-plumbing",
        action="store_true",
        help="Run offline plumbing check stamped DRY-RUN ONLY — NOT REAL LLM SCORES.",
    )
    parser.add_argument(
        "--dry-run-strategy",
        choices=("reference", "buggy"),
        default="reference",
        help="Plumbing strategy used only with --dry-run-plumbing (default: reference).",
    )
    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_arg_parser()
    args = parser.parse_args(argv)

    if args.max_steps < 1:
        print("Error: --max-steps must be >= 1.", file=sys.stderr)
        return 2
    if args.max_total_tokens < 1 and not args.dry_run_plumbing:
        print("Error: --max-total-tokens must be >= 1.", file=sys.stderr)
        return 2
    if (args.price_in_per_1m is None) != (args.price_out_per_1m is None):
        print("Error: provide both --price-in-per-1m and --price-out-per-1m, or neither.", file=sys.stderr)
        return 2

    if not args.dry_run_plumbing:
        if not args.provider:
            print(
                "Error: refusing to run without a real --provider "
                f"({', '.join(SUPPORTED_PROVIDERS)}). Use --dry-run-plumbing only for offline plumbing checks.",
                file=sys.stderr,
            )
            return 2
        provider = args.provider.strip().lower()
        if provider not in SUPPORTED_PROVIDERS:
            print(
                f"Error: refusing non-real/unsupported provider `{args.provider}`. "
                f"Allowed real providers: {', '.join(SUPPORTED_PROVIDERS)}. "
                "Use --dry-run-plumbing only for offline plumbing checks.",
                file=sys.stderr,
            )
            return 2
        if not args.model or not args.model.strip():
            print("Error: --model is required for real LLM evaluations.", file=sys.stderr)
            return 2
        model = args.model.strip()
        try:
            api_key = resolve_api_key(provider, args.api_key_env)
            config = EvalConfig(
                provider=provider,
                model=model,
                base_url=args.base_url,
                api_key_env=args.api_key_env,
                temperature=args.temperature,
                max_steps=args.max_steps,
                max_total_tokens=args.max_total_tokens,
                timeout_secs=args.timeout_secs,
                price_in_per_1m=args.price_in_per_1m,
                price_out_per_1m=args.price_out_per_1m,
                dry_run=False,
            )
            client = ProviderClient(config, api_key)
        except HarnessError as exc:
            print(f"Error: {exc}", file=sys.stderr)
            return 2

        def real_factory(_task: dict[str, Any]) -> CompletionFn:
            def _complete(_arm: str, system_prompt: str, user_prompt: str, _step: int) -> LLMResponse:
                return client.complete(system_prompt, user_prompt)

            return _complete

        completer_factory = real_factory
    else:
        provider = "dry-run-plumbing"
        model = f"plumbing:{args.dry_run_strategy}"
        config = EvalConfig(
            provider=provider,
            model=model,
            base_url=None,
            api_key_env=None,
            temperature=args.temperature,
            max_steps=args.max_steps,
            max_total_tokens=args.max_total_tokens,
            timeout_secs=args.timeout_secs,
            price_in_per_1m=args.price_in_per_1m,
            price_out_per_1m=args.price_out_per_1m,
            dry_run=True,
            dry_run_strategy=args.dry_run_strategy,
        )

        def dry_factory(task: dict[str, Any]) -> CompletionFn:
            return make_dry_run_completer(task, PACK_DIR, args.dry_run_strategy)

        completer_factory = dry_factory

    axiom_bin = locate_axiom_bin(args.axiom_bin)
    manifest = json.loads((PACK_DIR / "tasks.json").read_text(encoding="utf-8"))
    tasks = manifest["tasks"]
    if args.tasks:
        wanted = set(args.tasks)
        tasks = [t for t in tasks if t["id"] in wanted]
        missing = sorted(wanted - {t["id"] for t in tasks})
        if missing:
            print(f"Error: unknown task ID(s): {', '.join(missing)}", file=sys.stderr)
            return 2

    try:
        report = evaluate_tasks(tasks, PACK_DIR, axiom_bin, config, completer_factory)
    except HarnessError as exc:
        print(f"Error: {exc}", file=sys.stderr)
        return 1

    md = render_markdown_report(report)
    if args.out_json:
        out_json = Path(args.out_json)
        out_json.parent.mkdir(parents=True, exist_ok=True)
        out_json.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    if args.out_md:
        out_md = Path(args.out_md)
        out_md.parent.mkdir(parents=True, exist_ok=True)
        out_md.write_text(md, encoding="utf-8")

    print(md, end="")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
