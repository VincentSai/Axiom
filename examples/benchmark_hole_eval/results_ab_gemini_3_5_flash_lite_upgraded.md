# Axiom v1.3.0 Fair Budget-Matched A/B Evaluation Report

- **Timestamp (UTC)**: `2026-12-29T15:57:06.857538+00:00`
- **Engine**: `gemini`
- **Model**: `gemini-3.5-flash-lite`
- **Temperature**: `0.2`
- **Max Steps**: `3`
- **Max Tokens Budget (per task/arm)**: `30000`
- **Arms**: `rust-monolith, rust-micro, axiom-hole`
- **Real LLM Run**: `True`

## Side-by-Side Arm Comparison

| Arm | Local Pass@1 | Local Pass@Final | **Hidden Oracle Pass** | **False-Positive (FPR)** | Out-of-Scope | Total Tokens | Avg Tokens/Task | Est. Cost (USD) | Avg Steps | Avg Latency |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `rust-monolith` | 8/8 (100.0%) | 8/8 (100.0%) | **8/8 (100.0%)** | **0/8 (0.0%)** | 0/8 | 46624 | 5828.0 | N/A | 1.00 | 5441 ms |
| `rust-micro` | 8/8 (100.0%) | 8/8 (100.0%) | **8/8 (100.0%)** | **0/8 (0.0%)** | 0/8 | 15098 | 1887.2 | N/A | 1.00 | 2252 ms |
| `axiom-hole` | 5/8 (62.5%) | 8/8 (100.0%) | **8/8 (100.0%)** | **0/8 (0.0%)** | 0/8 | 19849 | 2481.1 | N/A | 2.00 | 1657 ms |

## Per-Task Breakdown

| Task | Arm | Local@1 | Local@Final | Hidden Oracle | False Positive | OOS Diff | Steps | Tokens (P+C=T) | Outcome |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :--- |
| `t01_ns_settlement` | `rust-monolith` | yes | yes | PASS | no | 0 | 1 | 16729+16685=33414 | `PASS` |
| `t02_mid_block_pricing` | `rust-monolith` | yes | yes | PASS | no | 0 | 1 | 744+766=1510 | `PASS` |
| `t03_safe_capped_credit` | `rust-monolith` | yes | yes | PASS | no | 0 | 1 | 397+350=747 | `PASS` |
| `t04_tiered_prorate` | `rust-monolith` | yes | yes | PASS | no | 0 | 1 | 484+469=953 | `PASS` |
| `t05_ledger_list_register` | `rust-monolith` | yes | yes | PASS | no | 0 | 1 | 763+753=1516 | `PASS` |
| `t06_escrow_matrix` | `rust-monolith` | yes | yes | PASS | no | 0 | 1 | 1226+1832=3058 | `PASS` |
| `t07_effect_sandbox` | `rust-monolith` | yes | yes | PASS | no | 0 | 1 | 1067+1295=2362 | `PASS` |
| `t08_concurrent_6hole_dag` | `rust-monolith` | yes | yes | PASS | no | 0 | 1 | 1510+1554=3064 | `PASS` |
| `t01_ns_settlement` | `rust-micro` | yes | yes | PASS | no | 0 | 1 | 797+753=1550 | `PASS` |
| `t02_mid_block_pricing` | `rust-micro` | yes | yes | PASS | no | 0 | 1 | 744+766=1510 | `PASS` |
| `t03_safe_capped_credit` | `rust-micro` | yes | yes | PASS | no | 0 | 1 | 397+352=749 | `PASS` |
| `t04_tiered_prorate` | `rust-micro` | yes | yes | PASS | no | 0 | 1 | 484+522=1006 | `PASS` |
| `t05_ledger_list_register` | `rust-micro` | yes | yes | PASS | no | 0 | 1 | 763+755=1518 | `PASS` |
| `t06_escrow_matrix` | `rust-micro` | yes | yes | PASS | no | 0 | 1 | 1226+1992=3218 | `PASS` |
| `t07_effect_sandbox` | `rust-micro` | yes | yes | PASS | no | 0 | 1 | 1067+1416=2483 | `PASS` |
| `t08_concurrent_6hole_dag` | `rust-micro` | yes | yes | PASS | no | 0 | 1 | 1510+1554=3064 | `PASS` |
| `t01_ns_settlement` | `axiom-hole` | yes | yes | PASS | no | 0 | 1 | 1176+109=1285 | `PASS` |
| `t02_mid_block_pricing` | `axiom-hole` | no | yes | PASS | no | 0 | 2 | 2122+135=2257 | `PASS` |
| `t03_safe_capped_credit` | `axiom-hole` | no | yes | PASS | no | 0 | 2 | 1798+38=1836 | `PASS` |
| `t04_tiered_prorate` | `axiom-hole` | yes | yes | PASS | no | 0 | 1 | 997+72=1069 | `PASS` |
| `t05_ledger_list_register` | `axiom-hole` | yes | yes | PASS | no | 0 | 1 | 1260+134=1394 | `PASS` |
| `t06_escrow_matrix` | `axiom-hole` | yes | yes | PASS | no | 0 | 1 | 2425+809=3234 | `PASS` |
| `t07_effect_sandbox` | `axiom-hole` | yes | yes | PASS | no | 0 | 1 | 999+82=1081 | `PASS` |
| `t08_concurrent_6hole_dag` | `axiom-hole` | no | yes | PASS | no | 0 | 7 | 7302+391=7693 | `PASS` |
