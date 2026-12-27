# Axiom LLM Self-Healing Benchmark Report

- **Timestamp (UTC)**: `2026-12-27T02:22:51.341960+00:00`
- **Engine**: `openai-compat`
- **Model**: `gpt-4o-mini`
- **Base URL**: `https://api.chatanywhere.tech/v1/chat/completions`
- **Max Steps (`k`)**: `3`
- **Strict SMT Proof Gate**: `True`
- **Real LLM Run**: `True`

## Overall Summary

| Metric | Value |
| :--- | :--- |
| Total Tasks | 15 |
| `pass@1` | 12/15 (80.0%) |
| `healed_pass@3` | 14/15 (93.3%) |
| `healing_lift` | +2 (+13.3 pp) |
| Avg Steps | 1.27 |
| Avg Latency | 3630 ms |

## Per-Tier Breakdown

| Tier | Tasks | `pass@1` | `healed_pass@k` | `healing_lift` | Avg Steps | Avg Latency |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| tier_1 | 5 | 5/5 (100.0%) | 5/5 (100.0%) | +0 (+0.0 pp) | 1.00 | 2874 ms |
| tier_2 | 5 | 4/5 (80.0%) | 4/5 (80.0%) | +0 (+0.0 pp) | 1.40 | 3691 ms |
| tier_3 | 5 | 3/5 (60.0%) | 5/5 (100.0%) | +2 (+40.0 pp) | 1.40 | 4325 ms |

## Failure Breakdown

| Category | Count |
| :--- | :---: |
| `heal_exhausted:REJECTED` | 1 |

## Task Results

| Task | Tier | `pass@1` | `healed` | Steps | Latency (ms) | Outcome |
| :--- | :---: | :---: | :---: | :---: | :---: | :--- |
| `01_abs_i64` | T1 | yes | yes | 1 | 3160 | PROVED |
| `02_clamp_range` | T1 | yes | yes | 1 | 3125 | PROVED |
| `03_safe_divide` | T1 | yes | yes | 1 | 3011 | PROVED |
| `04_max3` | T1 | yes | yes | 1 | 2289 | PROVED |
| `05_saturating_sub_nonneg` | T1 | yes | yes | 1 | 2785 | PROVED |
| `06_decimal_discount` | T2 | yes | yes | 1 | 3128 | PROVED |
| `07_account_deposit` | T2 | yes | yes | 1 | 3248 | PROVED |
| `08_account_transfer_fee` | T2 | yes | yes | 1 | 3896 | PROVED |
| `09_nested_order_invariant` | T2 | yes | yes | 1 | 3108 | PROVED |
| `10_ghost_spec_balance` | T2 | no | no | 3 | 5075 | heal_exhausted:REJECTED |
| `11_enum_state_transition` | T3 | no | yes | 2 | 6529 | PROVED |
| `12_enum_payload_refund` | T3 | yes | yes | 1 | 2869 | PROVED |
| `13_effectful_ledger_guard` | T3 | yes | yes | 1 | 3034 | PROVED |
| `14_overflow_safe_midpoint` | T3 | no | yes | 2 | 6162 | PROVED |
| `15_piecewise_tax_bracket` | T3 | yes | yes | 1 | 3028 | PROVED |
