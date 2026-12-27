# Axiom LLM Self-Healing Benchmark Report

- **Timestamp (UTC)**: `2026-12-27T03:11:43.343152+00:00`
- **Engine**: `openai-compat`
- **Model**: `gpt-4.1-mini`
- **Base URL**: `https://api.chatanywhere.tech/v1/chat/completions`
- **Max Steps (`k`)**: `3`
- **Strict SMT Proof Gate**: `True`
- **Real LLM Run**: `True`

## Overall Summary

| Metric | Value |
| :--- | :--- |
| Total Tasks | 15 |
| `pass@1` | 12/15 (80.0%) |
| `healed_pass@3` | 13/15 (86.7%) |
| `healing_lift` | +1 (+6.7 pp) |
| Avg Steps | 1.33 |
| Avg Latency | 3958 ms |

## Per-Tier Breakdown

| Tier | Tasks | `pass@1` | `healed_pass@k` | `healing_lift` | Avg Steps | Avg Latency |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| tier_1 | 5 | 4/5 (80.0%) | 4/5 (80.0%) | +0 (+0.0 pp) | 1.40 | 4600 ms |
| tier_2 | 5 | 3/5 (60.0%) | 4/5 (80.0%) | +1 (+20.0 pp) | 1.60 | 3963 ms |
| tier_3 | 5 | 5/5 (100.0%) | 5/5 (100.0%) | +0 (+0.0 pp) | 1.00 | 3312 ms |

## Failure Breakdown

| Category | Count |
| :--- | :---: |
| `heal_exhausted:REJECTED` | 2 |

## Task Results

| Task | Tier | `pass@1` | `healed` | Steps | Latency (ms) | Outcome |
| :--- | :---: | :---: | :---: | :---: | :---: | :--- |
| `01_abs_i64` | T1 | yes | yes | 1 | 3042 | PROVED |
| `02_clamp_range` | T1 | yes | yes | 1 | 3081 | PROVED |
| `03_safe_divide` | T1 | no | no | 3 | 4303 | heal_exhausted:REJECTED |
| `04_max3` | T1 | yes | yes | 1 | 9869 | PROVED |
| `05_saturating_sub_nonneg` | T1 | yes | yes | 1 | 2704 | PROVED |
| `06_decimal_discount` | T2 | no | no | 3 | 5293 | heal_exhausted:REJECTED |
| `07_account_deposit` | T2 | yes | yes | 1 | 3066 | PROVED |
| `08_account_transfer_fee` | T2 | no | yes | 2 | 5984 | PROVED |
| `09_nested_order_invariant` | T2 | yes | yes | 1 | 2481 | PROVED |
| `10_ghost_spec_balance` | T2 | yes | yes | 1 | 2988 | PROVED |
| `11_enum_state_transition` | T3 | yes | yes | 1 | 3696 | PROVED |
| `12_enum_payload_refund` | T3 | yes | yes | 1 | 3048 | PROVED |
| `13_effectful_ledger_guard` | T3 | yes | yes | 1 | 4029 | PROVED |
| `14_overflow_safe_midpoint` | T3 | yes | yes | 1 | 2832 | PROVED |
| `15_piecewise_tax_bracket` | T3 | yes | yes | 1 | 2955 | PROVED |
