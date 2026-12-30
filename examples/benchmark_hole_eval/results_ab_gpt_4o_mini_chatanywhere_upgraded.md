# Axiom v1.3.0 Fair Budget-Matched A/B Evaluation Report

- **Timestamp (UTC)**: `2026-12-29T15:58:57.509678+00:00`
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
| `rust-monolith` | 7/8 (87.5%) | 7/8 (87.5%) | **6/8 (75.0%)** | **1/8 (12.5%)** | 1/8 | 52211 | 6526.4 | N/A | 1.25 | 6725 ms |
| `rust-micro` | 8/8 (100.0%) | 8/8 (100.0%) | **7/8 (87.5%)** | **1/8 (12.5%)** | 0/8 | 11820 | 1477.5 | N/A | 1.00 | 6901 ms |
| `axiom-hole` | 4/8 (50.0%) | 5/8 (62.5%) | **5/8 (62.5%)** | **0/8 (0.0%)** | 0/8 | 25755 | 3219.4 | N/A | 2.50 | 6977 ms |

## Per-Task Breakdown

| Task | Arm | Local@1 | Local@Final | Hidden Oracle | False Positive | OOS Diff | Steps | Tokens (P+C=T) | Outcome |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :--- |
| `t01_ns_settlement` | `rust-monolith` | no | no | FAIL | no | 72 | 3 | 41122+533=41655 | `token_budget_exhausted` |
| `t02_mid_block_pricing` | `rust-monolith` | yes | yes | PASS | no | 0 | 1 | 623+591=1214 | `PASS` |
| `t03_safe_capped_credit` | `rust-monolith` | yes | yes | PASS | no | 0 | 1 | 354+230=584 | `PASS` |
| `t04_tiered_prorate` | `rust-monolith` | yes | yes | FAIL | YES | 0 | 1 | 437+325=762 | `false_positive_hidden_oracle_failed` |
| `t05_ledger_list_register` | `rust-monolith` | yes | yes | PASS | no | 0 | 1 | 632+571=1203 | `PASS` |
| `t06_escrow_matrix` | `rust-monolith` | yes | yes | PASS | no | 0 | 1 | 1067+1541=2608 | `PASS` |
| `t07_effect_sandbox` | `rust-monolith` | yes | yes | PASS | no | 0 | 1 | 881+809=1690 | `PASS` |
| `t08_concurrent_6hole_dag` | `rust-monolith` | yes | yes | PASS | no | 0 | 1 | 1266+1229=2495 | `PASS` |
| `t01_ns_settlement` | `rust-micro` | yes | yes | PASS | no | 0 | 1 | 653+578=1231 | `PASS` |
| `t02_mid_block_pricing` | `rust-micro` | yes | yes | PASS | no | 0 | 1 | 623+591=1214 | `PASS` |
| `t03_safe_capped_credit` | `rust-micro` | yes | yes | PASS | no | 0 | 1 | 354+267=621 | `PASS` |
| `t04_tiered_prorate` | `rust-micro` | yes | yes | FAIL | YES | 0 | 1 | 437+321=758 | `false_positive_hidden_oracle_failed` |
| `t05_ledger_list_register` | `rust-micro` | yes | yes | PASS | no | 0 | 1 | 632+571=1203 | `PASS` |
| `t06_escrow_matrix` | `rust-micro` | yes | yes | PASS | no | 0 | 1 | 1067+1541=2608 | `PASS` |
| `t07_effect_sandbox` | `rust-micro` | yes | yes | PASS | no | 0 | 1 | 881+809=1690 | `PASS` |
| `t08_concurrent_6hole_dag` | `rust-micro` | yes | yes | PASS | no | 0 | 1 | 1266+1229=2495 | `PASS` |
| `t01_ns_settlement` | `axiom-hole` | yes | yes | PASS | no | 0 | 1 | 1013+88=1101 | `PASS` |
| `t02_mid_block_pricing` | `axiom-hole` | no | yes | PASS | no | 0 | 2 | 1874+100=1974 | `PASS` |
| `t03_safe_capped_credit` | `axiom-hole` | no | no | FAIL | no | 0 | 3 | 2427+63=2490 | `axiom_rejected` |
| `t04_tiered_prorate` | `axiom-hole` | yes | yes | PASS | no | 0 | 1 | 919+57=976 | `PASS` |
| `t05_ledger_list_register` | `axiom-hole` | yes | yes | PASS | no | 0 | 1 | 1081+108=1189 | `PASS` |
| `t06_escrow_matrix` | `axiom-hole` | no | no | FAIL | no | 0 | 3 | 7568+1938=9506 | `axiom_rejected` |
| `t07_effect_sandbox` | `axiom-hole` | no | no | FAIL | no | 0 | 3 | 3055+267=3322 | `axiom_rejected` |
| `t08_concurrent_6hole_dag` | `axiom-hole` | yes | yes | PASS | no | 0 | 6 | 4961+236=5197 | `PASS` |
