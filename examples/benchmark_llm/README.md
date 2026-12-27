# Axiom v1.3.0 Real LLM Self-Healing Benchmark Suite

A validated **15-task tiered typed-hole (`?hole`) benchmark suite** and **stdlib-only cross-platform runner** designed to measure real LLM code synthesis and Z3 counterexample-guided self-healing (`pass@1`, `healed_pass@k`, `healing_lift`).

> **Honesty Guarantee — Real Live Results Only**
>
> All recorded scores below were generated directly against live LLM endpoints using `target/release/axiom.exe` with strict Z3 SMT verification (`--strict`, `max_steps = 3`, `timeout_secs = 60`). The runner refuses `--engine mock` by default; passing `--dry-run-mock` is strictly for pipeline plumbing checks and stamps all outputs with `DRY-RUN ONLY (MOCK ENGINE — NOT A REAL LLM)`.

## Recorded Live Benchmark Runs (2026-12-27, commit `d42e3a1`)

| Engine | Model | `pass@1` | `healed_pass@3` | `healing_lift` | Avg Steps | Avg Latency | Reports |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :--- |
| `gemini` | `gemini-3.5-flash-lite` | **15/15 (100.0%)** | **15/15 (100.0%)** | +0 (+0.0 pp) | 1.00 | 2335 ms | [MD](./results_gemini_3_5_flash_lite.md) / [JSON](./results_gemini_3_5_flash_lite.json) |
| `openai-compat` (ChatAnywhere) | `gpt-5.4-mini` | **15/15 (100.0%)** | **15/15 (100.0%)** | +0 (+0.0 pp) | 1.00 | 3048 ms | [MD](./results_gpt_5_4_mini_chatanywhere.md) / [JSON](./results_gpt_5_4_mini_chatanywhere.json) |
| `openai-compat` (ChatAnywhere) | `deepseek-chat` | **15/15 (100.0%)** | **15/15 (100.0%)** | +0 (+0.0 pp) | 1.00 | 4060 ms | [MD](./results_deepseek_chat_chatanywhere.md) / [JSON](./results_deepseek_chat_chatanywhere.json) |
| `openai-compat` (ChatAnywhere) | `gpt-4o-mini` | 13/15 (86.7%) | **14/15 (93.3%)** | +1 (+6.7 pp) | 1.27 | 3631 ms | [MD](./results_gpt_4o_mini_chatanywhere.md) / [JSON](./results_gpt_4o_mini_chatanywhere.json) |
| `openai-compat` (ChatAnywhere) | `gpt-4.1-mini` | 12/15 (80.0%) | 13/15 (86.7%) | +1 (+6.7 pp) | 1.33 | 3958 ms | [MD](./results_gpt_4_1_mini_chatanywhere.md) / [JSON](./results_gpt_4_1_mini_chatanywhere.json) |

### Key DX Impact & Self-Healing Observations
- **Before vs. After `d42e3a1`** (added `Type { ...base, field: val }`, actionable `match` record-pattern/tuple diagnostics, and updated prompt guidance):
  - `gemini-3.5-flash-lite` improved from `13/15 (86.7%)` → **`15/15 (100.0%)` `pass@1`** (`avg_steps` `1.13` → `1.00`).
  - `gpt-4o-mini` flipped both `10_ghost_spec_balance` (previously exhausted trying record destructuring) and `11_enum_state_transition` (previously hit tuple-match syntax error on step 1) to **`pass@1`** (`12/15` → `13/15` `pass@1`, `14/15` `healed_pass@3`).
- **`gpt-4o-mini` remaining friction**: Tried Rust-style `match` guards (`v if ... => ...`); self-healed `07_account_deposit` on step 3, exhausted 3 steps on `15_piecewise_tax_bracket`.
- **`gpt-4.1-mini` remaining friction**: Self-healed `08_account_transfer_fee` on step 2 (from field shorthand `fee` to `fee: fee`), exhausted 3 steps on `03_safe_divide` (single `=` instead of `==`) and `06_decimal_discount` (non-existent `::Decimal` / `` `as` Decimal `` cast syntax).
- **Prior baseline run (commit `d7714e5`)**: `gemini-3.5-flash-lite` scored `13/15` `pass@1` / `15/15` `healed_pass@3`; `gpt-4o-mini` scored `12/15` `pass@1` / `14/15` `healed_pass@3` (including Z3 counterexample-guided healing on `14_overflow_safe_midpoint` where `safe_midpoint::ensures_2` caught an off-by-one `+ 1` at `lo=0, hi=1`).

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
