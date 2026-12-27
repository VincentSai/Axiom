# Axiom LLM Self-Healing Benchmark Report

- **Timestamp (UTC)**: `2026-12-27T03:12:29.176753+00:00`
- **Engine**: `openai-compat`
- **Model**: `gpt-5.4-mini`
- **Base URL**: `https://api.chatanywhere.tech/v1/chat/completions`
- **Max Steps (`k`)**: `3`
- **Strict SMT Proof Gate**: `True`
- **Real LLM Run**: `True`

## Overall Summary

| Metric | Value |
| :--- | :--- |
| Total Tasks | 15 |
| `pass@1` | 15/15 (100.0%) |
| `healed_pass@3` | 15/15 (100.0%) |
| `healing_lift` | +0 (+0.0 pp) |
| Avg Steps | 1.00 |
| Avg Latency | 3048 ms |

## Per-Tier Breakdown

| Tier | Tasks | `pass@1` | `healed_pass@k` | `healing_lift` | Avg Steps | Avg Latency |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| tier_1 | 5 | 5/5 (100.0%) | 5/5 (100.0%) | +0 (+0.0 pp) | 1.00 | 3082 ms |
| tier_2 | 5 | 5/5 (100.0%) | 5/5 (100.0%) | +0 (+0.0 pp) | 1.00 | 3028 ms |
| tier_3 | 5 | 5/5 (100.0%) | 5/5 (100.0%) | +0 (+0.0 pp) | 1.00 | 3035 ms |

## Task Results

| Task | Tier | `pass@1` | `healed` | Steps | Latency (ms) | Outcome |
| :--- | :---: | :---: | :---: | :---: | :---: | :--- |
| `01_abs_i64` | T1 | yes | yes | 1 | 3523 | PROVED |
| `02_clamp_range` | T1 | yes | yes | 1 | 3254 | PROVED |
| `03_safe_divide` | T1 | yes | yes | 1 | 3157 | PROVED |
| `04_max3` | T1 | yes | yes | 1 | 2516 | PROVED |
| `05_saturating_sub_nonneg` | T1 | yes | yes | 1 | 2961 | PROVED |
| `06_decimal_discount` | T2 | yes | yes | 1 | 2986 | PROVED |
| `07_account_deposit` | T2 | yes | yes | 1 | 3155 | PROVED |
| `08_account_transfer_fee` | T2 | yes | yes | 1 | 2839 | PROVED |
| `09_nested_order_invariant` | T2 | yes | yes | 1 | 3322 | PROVED |
| `10_ghost_spec_balance` | T2 | yes | yes | 1 | 2836 | PROVED |
| `11_enum_state_transition` | T3 | yes | yes | 1 | 2707 | PROVED |
| `12_enum_payload_refund` | T3 | yes | yes | 1 | 2766 | PROVED |
| `13_effectful_ledger_guard` | T3 | yes | yes | 1 | 2715 | PROVED |
| `14_overflow_safe_midpoint` | T3 | yes | yes | 1 | 3061 | PROVED |
| `15_piecewise_tax_bracket` | T3 | yes | yes | 1 | 3926 | PROVED |
