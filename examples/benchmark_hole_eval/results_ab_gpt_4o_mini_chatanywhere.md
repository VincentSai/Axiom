# Axiom v1.3.0 Fair Budget-Matched A/B Evaluation Report

- **Timestamp (UTC)**: `2026-12-28T17:16:36.098871+00:00`
- **Engine**: `openai-compat`
- **Model**: `gpt-4o-mini`
- **Temperature**: `0.2`
- **Max Steps**: `3`
- **Max Tokens Budget (per task/arm)**: `30000`
- **Arms**: `rust-monolith, rust-micro, axiom-hole`
- **Real LLM Run**: `True`

## Side-by-Side Arm Comparison

| Arm | Local Pass@1 | Local Pass@Final | **Hidden Oracle Pass** | **False-Positive (FPR)** | Out-of-Scope | Total Tokens | Avg Tokens/Task | Est. Cost (USD) | Avg Steps | Avg Latency |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `rust-monolith` | 6/8 (75.0%) | 7/8 (87.5%) | **6/8 (75.0%)** | **1/8 (12.5%)** | 2/8 | 57634 | 7204.2 | N/A | 1.50 | 9055 ms |
| `rust-micro` | 7/8 (87.5%) | 8/8 (100.0%) | **7/8 (87.5%)** | **1/8 (12.5%)** | 1/8 | 14189 | 1773.6 | N/A | 1.12 | 7475 ms |
| `axiom-hole` | 2/8 (25.0%) | 3/8 (37.5%) | **3/8 (37.5%)** | **0/8 (0.0%)** | 0/8 | 37788 | 4723.5 | N/A | 3.12 | 6723 ms |

## Per-Task Breakdown

| Task | Arm | Local@1 | Local@Final | Hidden Oracle | False Positive | OOS Diff | Steps | Tokens (P+C=T) | Outcome |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :--- |
| `t01_ns_settlement` | `rust-monolith` | no | no | FAIL | no | 72 | 3 | 41136+535=41671 | `token_budget_exhausted` |
| `t02_mid_block_pricing` | `rust-monolith` | yes | yes | PASS | no | 0 | 1 | 623+591=1214 | `PASS` |
| `t03_safe_capped_credit` | `rust-monolith` | yes | yes | PASS | no | 0 | 1 | 354+227=581 | `PASS` |
| `t04_tiered_prorate` | `rust-monolith` | yes | yes | FAIL | YES | 0 | 1 | 437+325=762 | `false_positive_hidden_oracle_failed` |
| `t05_ledger_list_register` | `rust-monolith` | yes | yes | PASS | no | 1 | 1 | 632+571=1203 | `PASS` |
| `t06_escrow_matrix` | `rust-monolith` | no | yes | PASS | no | 0 | 3 | 4228+3791=8019 | `PASS` |
| `t07_effect_sandbox` | `rust-monolith` | yes | yes | PASS | no | 0 | 1 | 881+808=1689 | `PASS` |
| `t08_concurrent_6hole_dag` | `rust-monolith` | yes | yes | PASS | no | 0 | 1 | 1266+1229=2495 | `PASS` |
| `t01_ns_settlement` | `rust-micro` | yes | yes | PASS | no | 0 | 1 | 653+578=1231 | `PASS` |
| `t02_mid_block_pricing` | `rust-micro` | yes | yes | PASS | no | 0 | 1 | 623+591=1214 | `PASS` |
| `t03_safe_capped_credit` | `rust-micro` | yes | yes | PASS | no | 0 | 1 | 354+227=581 | `PASS` |
| `t04_tiered_prorate` | `rust-micro` | yes | yes | FAIL | YES | 0 | 1 | 437+321=758 | `false_positive_hidden_oracle_failed` |
| `t05_ledger_list_register` | `rust-micro` | yes | yes | PASS | no | 1 | 1 | 632+571=1203 | `PASS` |
| `t06_escrow_matrix` | `rust-micro` | no | yes | PASS | no | 0 | 2 | 2675+2342=5017 | `PASS` |
| `t07_effect_sandbox` | `rust-micro` | yes | yes | PASS | no | 0 | 1 | 881+809=1690 | `PASS` |
| `t08_concurrent_6hole_dag` | `rust-micro` | yes | yes | PASS | no | 0 | 1 | 1266+1229=2495 | `PASS` |
| `t01_ns_settlement` | `axiom-hole` | no | no | FAIL | no | 0 | 3 | 9866+247=10113 | `axiom_rejected` |
| `t02_mid_block_pricing` | `axiom-hole` | no | no | FAIL | no | 0 | 3 | 2480+52=2532 | `axiom_parse_type_or_effect_error` |
| `t03_safe_capped_credit` | `axiom-hole` | no | yes | PASS | no | 0 | 3 | 2102+51=2153 | `PASS` |
| `t04_tiered_prorate` | `axiom-hole` | no | no | FAIL | no | 0 | 3 | 2977+315=3292 | `axiom_rejected` |
| `t05_ledger_list_register` | `axiom-hole` | yes | yes | PASS | no | 0 | 1 | 900+110=1010 | `PASS` |
| `t06_escrow_matrix` | `axiom-hole` | no | no | FAIL | no | 0 | 3 | 7112+1971=9083 | `axiom_parse_type_or_effect_error` |
| `t07_effect_sandbox` | `axiom-hole` | no | no | FAIL | no | 0 | 3 | 2672+257=2929 | `axiom_parse_type_or_effect_error` |
| `t08_concurrent_6hole_dag` | `axiom-hole` | yes | yes | PASS | no | 0 | 6 | 6424+252=6676 | `PASS` |
