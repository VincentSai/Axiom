# Axiom LLM Self-Healing Benchmark Report

- **Timestamp (UTC)**: `2026-12-27T03:13:23.748532+00:00`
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
| `pass@1` | 13/15 (86.7%) |
| `healed_pass@3` | 14/15 (93.3%) |
| `healing_lift` | +1 (+6.7 pp) |
| Avg Steps | 1.27 |
| Avg Latency | 3631 ms |

## Per-Tier Breakdown

| Tier | Tasks | `pass@1` | `healed_pass@k` | `healing_lift` | Avg Steps | Avg Latency |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| tier_1 | 5 | 5/5 (100.0%) | 5/5 (100.0%) | +0 (+0.0 pp) | 1.00 | 3020 ms |
| tier_2 | 5 | 4/5 (80.0%) | 5/5 (100.0%) | +1 (+20.0 pp) | 1.40 | 4018 ms |
| tier_3 | 5 | 4/5 (80.0%) | 4/5 (80.0%) | +0 (+0.0 pp) | 1.40 | 3854 ms |

## Failure Breakdown

| Category | Count |
| :--- | :---: |
| `heal_exhausted:REJECTED` | 1 |

## Task Results

| Task | Tier | `pass@1` | `healed` | Steps | Latency (ms) | Outcome |
| :--- | :---: | :---: | :---: | :---: | :---: | :--- |
| `01_abs_i64` | T1 | yes | yes | 1 | 2632 | PROVED |
| `02_clamp_range` | T1 | yes | yes | 1 | 3195 | PROVED |
| `03_safe_divide` | T1 | yes | yes | 1 | 2912 | PROVED |
| `04_max3` | T1 | yes | yes | 1 | 3102 | PROVED |
| `05_saturating_sub_nonneg` | T1 | yes | yes | 1 | 3257 | PROVED |
| `06_decimal_discount` | T2 | yes | yes | 1 | 3227 | PROVED |
| `07_account_deposit` | T2 | no | yes | 3 | 6661 | PROVED |
| `08_account_transfer_fee` | T2 | yes | yes | 1 | 4003 | PROVED |
| `09_nested_order_invariant` | T2 | yes | yes | 1 | 3305 | PROVED |
| `10_ghost_spec_balance` | T2 | yes | yes | 1 | 2892 | PROVED |
| `11_enum_state_transition` | T3 | yes | yes | 1 | 3413 | PROVED |
| `12_enum_payload_refund` | T3 | yes | yes | 1 | 3290 | PROVED |
| `13_effectful_ledger_guard` | T3 | yes | yes | 1 | 3187 | PROVED |
| `14_overflow_safe_midpoint` | T3 | yes | yes | 1 | 2849 | PROVED |
| `15_piecewise_tax_bracket` | T3 | no | no | 3 | 6534 | heal_exhausted:REJECTED |
