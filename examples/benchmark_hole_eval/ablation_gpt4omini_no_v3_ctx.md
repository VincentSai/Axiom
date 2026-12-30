# Axiom v1.3.0 Fair Budget-Matched A/B Evaluation Report

- **Timestamp (UTC)**: `2026-12-30T17:50:37.467807+00:00`
- **Engine**: `openai-compat`
- **Model**: `gpt-4o-mini`
- **Temperature**: `0.0`
- **Max Steps**: `3`
- **Max Tokens Budget (per task/arm)**: `30000` (`hard-preflight`)
- **Active Ablation Controls**: `disable_v3_context`
- **Arms**: `axiom-hole`
- **Real LLM Run**: `True`

## Side-by-Side Arm Comparison

| Arm | Local Pass@1 | Local Pass@Final | **Hidden Oracle Pass** | **False-Positive (FPR)** | Out-of-Scope | Total Tokens | Avg Tokens/Task | Est. Cost (USD) | Avg Steps | Avg Latency |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `axiom-hole` | 2/8 (25.0%) | 4/8 (50.0%) | **4/8 (50.0%)** | **0/8 (0.0%)** | 0/8 | 32832 | 4104.0 | N/A | 2.88 | 14744 ms |

## Per-Task Breakdown

| Task | Arm | Local@1 | Local@Final | Hidden Oracle | False Positive | OOS Diff | Steps | Tokens (P+C=T) | Outcome |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :--- |
| `t01_ns_settlement` | `axiom-hole` | no | no | FAIL | no | 0 | 3 | 6540+297=6837 | `axiom_rejected` |
| `t02_mid_block_pricing` | `axiom-hole` | no | yes | PASS | no | 0 | 2 | 1766+100=1866 | `PASS` |
| `t03_safe_capped_credit` | `axiom-hole` | no | yes | PASS | no | 0 | 2 | 1435+34=1469 | `PASS` |
| `t04_tiered_prorate` | `axiom-hole` | no | no | FAIL | no | 0 | 3 | 3071+241=3312 | `axiom_rejected` |
| `t05_ledger_list_register` | `axiom-hole` | yes | yes | PASS | no | 0 | 1 | 949+93=1042 | `PASS` |
| `t06_escrow_matrix` | `axiom-hole` | no | no | FAIL | no | 0 | 3 | 7341+1971=9312 | `axiom_rejected` |
| `t07_effect_sandbox` | `axiom-hole` | no | no | FAIL | no | 0 | 3 | 2986+585=3571 | `axiom_skipped` |
| `t08_concurrent_6hole_dag` | `axiom-hole` | yes | yes | PASS | no | 0 | 6 | 5177+246=5423 | `PASS` |
