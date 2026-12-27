# Axiom LLM Self-Healing Benchmark Report

- **Timestamp (UTC)**: `2026-12-27T03:10:43.860993+00:00`
- **Engine**: `openai-compat`
- **Model**: `deepseek-chat`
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
| Avg Latency | 4060 ms |

## Per-Tier Breakdown

| Tier | Tasks | `pass@1` | `healed_pass@k` | `healing_lift` | Avg Steps | Avg Latency |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| tier_1 | 5 | 5/5 (100.0%) | 5/5 (100.0%) | +0 (+0.0 pp) | 1.00 | 3832 ms |
| tier_2 | 5 | 5/5 (100.0%) | 5/5 (100.0%) | +0 (+0.0 pp) | 1.00 | 4084 ms |
| tier_3 | 5 | 5/5 (100.0%) | 5/5 (100.0%) | +0 (+0.0 pp) | 1.00 | 4264 ms |

## Task Results

| Task | Tier | `pass@1` | `healed` | Steps | Latency (ms) | Outcome |
| :--- | :---: | :---: | :---: | :---: | :---: | :--- |
| `01_abs_i64` | T1 | yes | yes | 1 | 4640 | PROVED |
| `02_clamp_range` | T1 | yes | yes | 1 | 3567 | PROVED |
| `03_safe_divide` | T1 | yes | yes | 1 | 3983 | PROVED |
| `04_max3` | T1 | yes | yes | 1 | 3501 | PROVED |
| `05_saturating_sub_nonneg` | T1 | yes | yes | 1 | 3468 | PROVED |
| `06_decimal_discount` | T2 | yes | yes | 1 | 4193 | PROVED |
| `07_account_deposit` | T2 | yes | yes | 1 | 3783 | PROVED |
| `08_account_transfer_fee` | T2 | yes | yes | 1 | 3989 | PROVED |
| `09_nested_order_invariant` | T2 | yes | yes | 1 | 4675 | PROVED |
| `10_ghost_spec_balance` | T2 | yes | yes | 1 | 3783 | PROVED |
| `11_enum_state_transition` | T3 | yes | yes | 1 | 3997 | PROVED |
| `12_enum_payload_refund` | T3 | yes | yes | 1 | 3843 | PROVED |
| `13_effectful_ledger_guard` | T3 | yes | yes | 1 | 5480 | PROVED |
| `14_overflow_safe_midpoint` | T3 | yes | yes | 1 | 4717 | PROVED |
| `15_piecewise_tax_bracket` | T3 | yes | yes | 1 | 3282 | PROVED |
