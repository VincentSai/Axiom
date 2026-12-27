# Axiom LLM Self-Healing Benchmark Report

- **Timestamp (UTC)**: `2026-12-27T03:09:55.329829+00:00`
- **Engine**: `gemini`
- **Model**: `gemini-3.5-flash-lite`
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
| Avg Latency | 2335 ms |

## Per-Tier Breakdown

| Tier | Tasks | `pass@1` | `healed_pass@k` | `healing_lift` | Avg Steps | Avg Latency |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| tier_1 | 5 | 5/5 (100.0%) | 5/5 (100.0%) | +0 (+0.0 pp) | 1.00 | 2520 ms |
| tier_2 | 5 | 5/5 (100.0%) | 5/5 (100.0%) | +0 (+0.0 pp) | 1.00 | 2325 ms |
| tier_3 | 5 | 5/5 (100.0%) | 5/5 (100.0%) | +0 (+0.0 pp) | 1.00 | 2160 ms |

## Task Results

| Task | Tier | `pass@1` | `healed` | Steps | Latency (ms) | Outcome |
| :--- | :---: | :---: | :---: | :---: | :---: | :--- |
| `01_abs_i64` | T1 | yes | yes | 1 | 2747 | PROVED |
| `02_clamp_range` | T1 | yes | yes | 1 | 2224 | PROVED |
| `03_safe_divide` | T1 | yes | yes | 1 | 2758 | PROVED |
| `04_max3` | T1 | yes | yes | 1 | 2037 | PROVED |
| `05_saturating_sub_nonneg` | T1 | yes | yes | 1 | 2836 | PROVED |
| `06_decimal_discount` | T2 | yes | yes | 1 | 2113 | PROVED |
| `07_account_deposit` | T2 | yes | yes | 1 | 2671 | PROVED |
| `08_account_transfer_fee` | T2 | yes | yes | 1 | 2683 | PROVED |
| `09_nested_order_invariant` | T2 | yes | yes | 1 | 2054 | PROVED |
| `10_ghost_spec_balance` | T2 | yes | yes | 1 | 2105 | PROVED |
| `11_enum_state_transition` | T3 | yes | yes | 1 | 1972 | PROVED |
| `12_enum_payload_refund` | T3 | yes | yes | 1 | 2281 | PROVED |
| `13_effectful_ledger_guard` | T3 | yes | yes | 1 | 2049 | PROVED |
| `14_overflow_safe_midpoint` | T3 | yes | yes | 1 | 2040 | PROVED |
| `15_piecewise_tax_bracket` | T3 | yes | yes | 1 | 2460 | PROVED |
