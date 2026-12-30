# Axiom v1.3.0 Fair Budget-Matched A/B Evaluation Report

- **Timestamp (UTC)**: `2026-12-30T17:53:39.787834+00:00`
- **Engine**: `openai-compat`
- **Model**: `gpt-4o-mini`
- **Temperature**: `0.0`
- **Max Steps**: `3`
- **Max Tokens Budget (per task/arm)**: `30000` (`hard-preflight`)
- **Active Ablation Controls**: `disable_mul_div_floor_hint, forbid_mul_div_floor`
- **Arms**: `axiom-hole`
- **Real LLM Run**: `True`

## Side-by-Side Arm Comparison

| Arm | Local Pass@1 | Local Pass@Final | **Hidden Oracle Pass** | **False-Positive (FPR)** | Out-of-Scope | Total Tokens | Avg Tokens/Task | Est. Cost (USD) | Avg Steps | Avg Latency |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `axiom-hole` | 3/8 (37.5%) | 5/8 (62.5%) | **5/8 (62.5%)** | **0/8 (0.0%)** | 0/8 | 26331 | 3291.4 | N/A | 2.62 | 16458 ms |

## Per-Task Breakdown

| Task | Arm | Local@1 | Local@Final | Hidden Oracle | False Positive | OOS Diff | Steps | Tokens (P+C=T) | Outcome |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :--- |
| `t01_ns_settlement` | `axiom-hole` | yes | yes | PASS | no | 0 | 1 | 964+88=1052 | `PASS` |
| `t02_mid_block_pricing` | `axiom-hole` | no | yes | PASS | no | 0 | 2 | 1774+94=1868 | `PASS` |
| `t03_safe_capped_credit` | `axiom-hole` | no | yes | PASS | no | 0 | 2 | 1525+34=1559 | `PASS` |
| `t04_tiered_prorate` | `axiom-hole` | no | no | FAIL | no | 0 | 3 | 3003+193=3196 | `axiom_rejected` |
| `t05_ledger_list_register` | `axiom-hole` | yes | yes | PASS | no | 0 | 1 | 1032+108=1140 | `PASS` |
| `t06_escrow_matrix` | `axiom-hole` | no | no | FAIL | no | 0 | 3 | 7443+1971=9414 | `axiom_rejected` |
| `t07_effect_sandbox` | `axiom-hole` | no | no | FAIL | no | 0 | 3 | 2908+267=3175 | `axiom_rejected` |
| `t08_concurrent_6hole_dag` | `axiom-hole` | yes | yes | PASS | no | 0 | 6 | 4667+260=4927 | `PASS` |
