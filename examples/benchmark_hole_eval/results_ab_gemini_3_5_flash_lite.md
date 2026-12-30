# Axiom v1.3.0 Fair Budget-Matched A/B Evaluation Report

- **Timestamp (UTC)**: `2026-12-28T17:14:25.150218+00:00`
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
| `rust-monolith` | 8/8 (100.0%) | 8/8 (100.0%) | **8/8 (100.0%)** | **0/8 (0.0%)** | 1/8 | 46736 | 5842.0 | N/A | 1.00 | 5122 ms |
| `rust-micro` | 8/8 (100.0%) | 8/8 (100.0%) | **8/8 (100.0%)** | **0/8 (0.0%)** | 1/8 | 14976 | 1872.0 | N/A | 1.00 | 2125 ms |
| `axiom-hole` | 4/8 (50.0%) | 7/8 (87.5%) | **7/8 (87.5%)** | **0/8 (0.0%)** | 0/8 | 25725 | 3215.6 | N/A | 2.25 | 1718 ms |

## Per-Task Breakdown

| Task | Arm | Local@1 | Local@Final | Hidden Oracle | False Positive | OOS Diff | Steps | Tokens (P+C=T) | Outcome |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :--- |
| `t01_ns_settlement` | `rust-monolith` | yes | yes | PASS | no | 0 | 1 | 16729+16685=33414 | `PASS` |
| `t02_mid_block_pricing` | `rust-monolith` | yes | yes | PASS | no | 0 | 1 | 744+766=1510 | `PASS` |
| `t03_safe_capped_credit` | `rust-monolith` | yes | yes | PASS | no | 0 | 1 | 397+385=782 | `PASS` |
| `t04_tiered_prorate` | `rust-monolith` | yes | yes | PASS | no | 0 | 1 | 484+521=1005 | `PASS` |
| `t05_ledger_list_register` | `rust-monolith` | yes | yes | PASS | no | 1 | 1 | 763+755=1518 | `PASS` |
| `t06_escrow_matrix` | `rust-monolith` | yes | yes | PASS | no | 0 | 1 | 1226+1832=3058 | `PASS` |
| `t07_effect_sandbox` | `rust-monolith` | yes | yes | PASS | no | 0 | 1 | 1067+1318=2385 | `PASS` |
| `t08_concurrent_6hole_dag` | `rust-monolith` | yes | yes | PASS | no | 0 | 1 | 1510+1554=3064 | `PASS` |
| `t01_ns_settlement` | `rust-micro` | yes | yes | PASS | no | 0 | 1 | 797+753=1550 | `PASS` |
| `t02_mid_block_pricing` | `rust-micro` | yes | yes | PASS | no | 0 | 1 | 744+766=1510 | `PASS` |
| `t03_safe_capped_credit` | `rust-micro` | yes | yes | PASS | no | 0 | 1 | 397+321=718 | `PASS` |
| `t04_tiered_prorate` | `rust-micro` | yes | yes | PASS | no | 0 | 1 | 484+519=1003 | `PASS` |
| `t05_ledger_list_register` | `rust-micro` | yes | yes | PASS | no | 1 | 1 | 763+755=1518 | `PASS` |
| `t06_escrow_matrix` | `rust-micro` | yes | yes | PASS | no | 0 | 1 | 1226+1992=3218 | `PASS` |
| `t07_effect_sandbox` | `rust-micro` | yes | yes | PASS | no | 0 | 1 | 1067+1328=2395 | `PASS` |
| `t08_concurrent_6hole_dag` | `rust-micro` | yes | yes | PASS | no | 0 | 1 | 1510+1554=3064 | `PASS` |
| `t01_ns_settlement` | `axiom-hole` | yes | yes | PASS | no | 0 | 1 | 3890+111=4001 | `PASS` |
| `t02_mid_block_pricing` | `axiom-hole` | no | yes | PASS | no | 0 | 2 | 1851+181=2032 | `PASS` |
| `t03_safe_capped_credit` | `axiom-hole` | no | yes | PASS | no | 0 | 2 | 1452+38=1490 | `PASS` |
| `t04_tiered_prorate` | `axiom-hole` | no | no | FAIL | no | 0 | 3 | 3108+223=3331 | `axiom_rejected` |
| `t05_ledger_list_register` | `axiom-hole` | yes | yes | PASS | no | 0 | 1 | 1054+144=1198 | `PASS` |
| `t06_escrow_matrix` | `axiom-hole` | yes | yes | PASS | no | 0 | 1 | 2276+809=3085 | `PASS` |
| `t07_effect_sandbox` | `axiom-hole` | yes | yes | PASS | no | 0 | 1 | 850+82=932 | `PASS` |
| `t08_concurrent_6hole_dag` | `axiom-hole` | no | yes | PASS | no | 0 | 7 | 9261+395=9656 | `PASS` |
