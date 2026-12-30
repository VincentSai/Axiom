# Axiom v1.3.0 Fair Budget-Matched A/B Evaluation Report

- **Timestamp (UTC)**: `2026-12-30T17:55:52.560152+00:00`
- **Engine**: `openai-compat`
- **Model**: `gpt-4o-mini`
- **Temperature**: `0.0`
- **Max Steps**: `3`
- **Max Tokens Budget (per task/arm)**: `30000` (`hard-preflight`)
- **Arms**: `rust-monolith`
- **Real LLM Run**: `True`

## Side-by-Side Arm Comparison

| Arm | Local Pass@1 | Local Pass@Final | **Hidden Oracle Pass** | **False-Positive (FPR)** | Out-of-Scope | Total Tokens | Avg Tokens/Task | Est. Cost (USD) | Avg Steps | Avg Latency |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `rust-monolith` | 0/1 (0.0%) | 0/1 (0.0%) | **0/1 (0.0%)** | **0/1 (0.0%)** | 1/1 | 27615 | 27615.0 | N/A | 2.00 | 8209 ms |

## Per-Task Breakdown

| Task | Arm | Local@1 | Local@Final | Hidden Oracle | False Positive | OOS Diff | Steps | Tokens (P+C=T) | Outcome |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :--- |
| `t01_ns_settlement` | `rust-monolith` | no | no | FAIL | no | 72 | 2 | 27259+356=27615 | `token_budget_exhausted` |
