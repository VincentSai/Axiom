# Axiom LLM Self-Healing Benchmark Report

- **Timestamp (UTC)**: `2026-12-27T02:22:11.649048+00:00`
- **Engine**: `gemini`
- **Model**: `gemini-3.5-flash-lite`
- **Max Steps (`k`)**: `3`
- **Strict SMT Proof Gate**: `True`
- **Real LLM Run**: `True`

## Overall Summary

| Metric | Value |
| :--- | :--- |
| Total Tasks | 15 |
| `pass@1` | 13/15 (86.7%) |
| `healed_pass@3` | 15/15 (100.0%) |
| `healing_lift` | +2 (+13.3 pp) |
| Avg Steps | 1.13 |
| Avg Latency | 2253 ms |

## Per-Tier Breakdown

| Tier | Tasks | `pass@1` | `healed_pass@k` | `healing_lift` | Avg Steps | Avg Latency |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| tier_1 | 5 | 5/5 (100.0%) | 5/5 (100.0%) | +0 (+0.0 pp) | 1.00 | 2196 ms |
| tier_2 | 5 | 3/5 (60.0%) | 5/5 (100.0%) | +2 (+40.0 pp) | 1.40 | 2529 ms |
| tier_3 | 5 | 5/5 (100.0%) | 5/5 (100.0%) | +0 (+0.0 pp) | 1.00 | 2034 ms |

## Task Results

| Task | Tier | `pass@1` | `healed` | Steps | Latency (ms) | Outcome |
| :--- | :---: | :---: | :---: | :---: | :---: | :--- |
| `01_abs_i64` | T1 | yes | yes | 1 | 2818 | PROVED |
| `02_clamp_range` | T1 | yes | yes | 1 | 2128 | PROVED |
| `03_safe_divide` | T1 | yes | yes | 1 | 2155 | PROVED |
| `04_max3` | T1 | yes | yes | 1 | 1751 | PROVED |
| `05_saturating_sub_nonneg` | T1 | yes | yes | 1 | 2126 | PROVED |
| `06_decimal_discount` | T2 | yes | yes | 1 | 1923 | PROVED |
| `07_account_deposit` | T2 | yes | yes | 1 | 2211 | PROVED |
| `08_account_transfer_fee` | T2 | yes | yes | 1 | 2738 | PROVED |
| `09_nested_order_invariant` | T2 | no | yes | 2 | 2806 | PROVED |
| `10_ghost_spec_balance` | T2 | no | yes | 2 | 2965 | PROVED |
| `11_enum_state_transition` | T3 | yes | yes | 1 | 2029 | PROVED |
| `12_enum_payload_refund` | T3 | yes | yes | 1 | 2003 | PROVED |
| `13_effectful_ledger_guard` | T3 | yes | yes | 1 | 1970 | PROVED |
| `14_overflow_safe_midpoint` | T3 | yes | yes | 1 | 2010 | PROVED |
| `15_piecewise_tax_bracket` | T3 | yes | yes | 1 | 2158 | PROVED |
