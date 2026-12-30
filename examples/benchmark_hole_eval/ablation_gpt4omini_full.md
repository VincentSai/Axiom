# Axiom v1.3.0 Fair Budget-Matched A/B Evaluation Report

- **Timestamp (UTC)**: `2026-12-30T17:47:43.464787+00:00`
- **Engine**: `openai-compat`
- **Model**: `gpt-4o-mini`
- **Temperature**: `0.0`
- **Max Steps**: `3`
- **Max Tokens Budget (per task/arm)**: `30000` (`hard-preflight`)
- **Arms**: `axiom-hole`
- **Real LLM Run**: `True`

## Side-by-Side Arm Comparison

| Arm | Local Pass@1 | Local Pass@Final | **Hidden Oracle Pass** | **False-Positive (FPR)** | Out-of-Scope | Total Tokens | Avg Tokens/Task | Est. Cost (USD) | Avg Steps | Avg Latency |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `axiom-hole` | 4/8 (50.0%) | 5/8 (62.5%) | **5/8 (62.5%)** | **0/8 (0.0%)** | 0/8 | 25745 | 3218.1 | N/A | 2.50 | 13674 ms |

## Per-Task Breakdown

| Task | Arm | Local@1 | Local@Final | Hidden Oracle | False Positive | OOS Diff | Steps | Tokens (P+C=T) | Outcome |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :--- |
| `t01_ns_settlement` | `axiom-hole` | yes | yes | PASS | no | 0 | 1 | 1013+88=1101 | `PASS` |
| `t02_mid_block_pricing` | `axiom-hole` | no | yes | PASS | no | 0 | 2 | 1874+100=1974 | `PASS` |
| `t03_safe_capped_credit` | `axiom-hole` | no | no | FAIL | no | 0 | 3 | 2427+62=2489 | `axiom_rejected` |
| `t04_tiered_prorate` | `axiom-hole` | yes | yes | PASS | no | 0 | 1 | 919+57=976 | `PASS` |
| `t05_ledger_list_register` | `axiom-hole` | yes | yes | PASS | no | 0 | 1 | 1081+91=1172 | `PASS` |
| `t06_escrow_matrix` | `axiom-hole` | no | no | FAIL | no | 0 | 3 | 7568+1938=9506 | `axiom_rejected` |
| `t07_effect_sandbox` | `axiom-hole` | no | no | FAIL | no | 0 | 3 | 3055+267=3322 | `axiom_rejected` |
| `t08_concurrent_6hole_dag` | `axiom-hole` | yes | yes | PASS | no | 0 | 6 | 4961+244=5205 | `PASS` |
