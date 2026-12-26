# Axiom v1.3.0 Real LLM Self-Healing Benchmark Suite

A validated **15-task tiered typed-hole (`?hole`) benchmark suite** and **stdlib-only cross-platform runner** designed to measure real LLM code synthesis and Z3 counterexample-guided self-healing (`pass@1`, `healed_pass@k`, `healing_lift`).

> **Honesty Guarantee — No Fabricated Scores**
>
> No real LLM benchmark score is recorded in this repository until this suite is executed against a live LLM endpoint (Ollama, OpenAI, Anthropic, Gemini, or an OpenAI-compatible server). The runner refuses `--engine mock` by default; passing `--dry-run-mock` is strictly for pipeline plumbing checks and stamps all outputs with `DRY-RUN ONLY (MOCK ENGINE — NOT A REAL LLM)`.

## Files

- [`tasks.json`](./tasks.json) — Task manifest (`id`, `tier`, `category`, `file`, `hole_id`, `description`, `reference_expr`).
- [`tasks/`](./tasks/) — 15 isolated `.ax` benchmark templates (each fails closed with `AX004` / `UnresolvedHole`).
- [`run_benchmark.py`](./run_benchmark.py) — Python 3 stdlib-only runner (cross-platform).
- [`run_benchmark.ps1`](./run_benchmark.ps1) — Windows PowerShell 5.1 wrapper.

## Task Suite (15 Tasks across 3 Tiers)

### Tier 1 — Scalar & Branching (5 tasks)

| ID | File | Hole ID | Description |
| :--- | :--- | :--- | :--- |
| `01_abs_i64` | `tasks/01_abs_i64.ax` | `abs_i64_impl` | Exact absolute value of a bounded signed 64-bit integer |
| `02_clamp_range` | `tasks/02_clamp_range.ax` | `clamp_range_impl` | Clamp `x` into closed interval `[lo, hi]` |
| `03_safe_divide` | `tasks/03_safe_divide.ax` | `safe_divide_impl` | Total integer division returning `fallback` on zero denominator |
| `04_max3` | `tasks/04_max3.ax` | `max3_impl` | Maximum of three `Int` values |
| `05_saturating_sub_nonneg` | `tasks/05_saturating_sub_nonneg.ax` | `saturating_sub_impl` | Non-negative saturating subtraction |

### Tier 2 — Decimal, Records & Invariants (5 tasks)

| ID | File | Hole ID | Description |
| :--- | :--- | :--- | :--- |
| `06_decimal_discount` | `tasks/06_decimal_discount.ax` | `decimal_discount_impl` | Basis-point (`0..=5000`) discount with exact fixed-point `Decimal` math |
| `07_account_deposit` | `tasks/07_account_deposit.ax` | `account_deposit_impl` | Deposit into invariant-guarded `Account` record |
| `08_account_transfer_fee` | `tasks/08_account_transfer_fee.ax` | `account_transfer_fee_impl` | Two-account transfer with flat fee and conservation postcondition |
| `09_nested_order_invariant` | `tasks/09_nested_order_invariant.ax` | `nested_order_impl` | Nested `Order` / `LineItem` free-shipping waiver preserving invariants |
| `10_ghost_spec_balance` | `tasks/10_ghost_spec_balance.ax` | `ghost_rebalance_impl` | Liquid-to-staked rebalance verified against `ghost fn vault_total` |

### Tier 3 — Enums, Exhaustive Match, Effects & Overflow-Safe Logic (5 tasks)

| ID | File | Hole ID | Description |
| :--- | :--- | :--- | :--- |
| `11_enum_state_transition` | `tasks/11_enum_state_transition.ax` | `enum_transition_impl` | Total `OrderStatus x OrderEvent` finite-state transition table |
| `12_enum_payload_refund` | `tasks/12_enum_payload_refund.ax` | `enum_refund_impl` | Net `Decimal` refund over payload-carrying `Payment` enum |
| `13_effectful_ledger_guard` | `tasks/13_effectful_ledger_guard.ax` | `ledger_guard_impl` | Pure withdrawal policy guard isolated from `effect AuditLog` shell |
| `14_overflow_safe_midpoint` | `tasks/14_overflow_safe_midpoint.ax` | `overflow_midpoint_impl` | Non-overflowing floor midpoint `lo + (hi - lo) / 2` up to `i64::MAX` |
| `15_piecewise_tax_bracket` | `tasks/15_piecewise_tax_bracket.ax` | `tax_bracket_impl` | Progressive 3-bracket tax using exact fixed-point `Decimal` arithmetic |

## 1. Validate the Benchmark Suite (No LLM Required)

Every task template must:
1. Fail closed with `AX004` (`UnresolvedHole`) under `axiom verify --json`.
2. In an isolated temp copy, pass `axiom pool submit --strict --json`, `axiom pool assemble --strict`, and `axiom verify --strict --check-contract-strength --fail-on-weak --json` with **zero weak contracts**.

```powershell
# Build the CLI (if not already built)
cargo build -p axiom-cli

# Validate all 15 tasks (Python)
python examples/benchmark_llm/run_benchmark.py --validate-suite

# Or via PowerShell 5.1 wrapper
.\examples\benchmark_llm\run_benchmark.ps1 -ValidateSuite
```

## 2. Run Live LLM Evaluations

All runs execute against isolated temporary copies of `tasks/*.ax` — the benchmark templates are never mutated.

### Local Ollama

```powershell
python examples/benchmark_llm/run_benchmark.py `
  --engine ollama `
  --model qwen2.5-coder:7b `
  --max-steps 3 `
  --timeout-secs 120 `
  --out-json results_ollama.json `
  --out-md results_ollama.md
```

### OpenAI

```powershell
$env:OPENAI_API_KEY = "sk-..."
python examples/benchmark_llm/run_benchmark.py `
  --engine openai `
  --model gpt-4o `
  --max-steps 3 `
  --out-json results_openai.json `
  --out-md results_openai.md
```

### Anthropic

```powershell
$env:ANTHROPIC_API_KEY = "sk-ant-..."
python examples/benchmark_llm/run_benchmark.py `
  --engine anthropic `
  --model claude-sonnet-4-5 `
  --max-steps 3 `
  --out-json results_anthropic.json `
  --out-md results_anthropic.md
```

### Google Gemini

```powershell
$env:GEMINI_API_KEY = "AIza..."
python examples/benchmark_llm/run_benchmark.py `
  --engine gemini `
  --model gemini-2.5-pro `
  --max-steps 3 `
  --out-json results_gemini.json `
  --out-md results_gemini.md
```

### OpenAI-Compatible Endpoint (vLLM, LM Studio, DeepSeek, etc.)

```powershell
$env:DEEPSEEK_API_KEY = "sk-..."
python examples/benchmark_llm/run_benchmark.py `
  --engine openai-compat `
  --base-url https://api.deepseek.com/v1/chat/completions `
  --model deepseek-coder `
  --api-key-env DEEPSEEK_API_KEY `
  --max-steps 3 `
  --out-json results_deepseek.json `
  --out-md results_deepseek.md
```

### PowerShell 5.1 Wrapper Example

```powershell
.\examples\benchmark_llm\run_benchmark.ps1 `
  -Engine ollama `
  -Model qwen2.5-coder:7b `
  -MaxSteps 3 `
  -OutJson results_ollama.json `
  -OutMd results_ollama.md
```

### Metrics Reported

- `pass@1` — Fraction of tasks proved on step 0 (`history[0].status == "ACCEPTED"` and `history[0].proved == true`).
- `healed_pass@k` — Fraction of tasks proved within `--max-steps k` via SMT counterexample-guided self-healing.
- `healing_lift` — Improvement from self-healing (`healed_pass@k - pass@1`, both count and percentage points).
- Per-tier breakdown (`tier_1`, `tier_2`, `tier_3`), average healing steps, latency in ms, and categorized failure breakdown.
