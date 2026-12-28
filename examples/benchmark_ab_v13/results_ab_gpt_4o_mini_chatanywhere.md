# Axiom v1.3.0 Fair Budget-Matched A/B Evaluation Report

- **Mode**: `real-llm-eval`
- **Provider / Model**: `openai-compat` / `gpt-4o-mini`
- **Temperature**: `0.0`
- **Max Steps / Task**: `3`
- **Hard Token Budget / Task / Arm**: `12000` total tokens
- **Pricing (per 1M in/out)**: `N/A` (unset)

## Side-by-Side Summary

| Metric | Rust + Local Tests | Axiom + SMT |
| :--- | ---: | ---: |
| Tasks Evaluated | 8 | 8 |
| Local Pass Rate | 7/8 (87.5%) | 7/8 (87.5%) |
| Hidden Business Acceptance | 3/8 (37.5%) | 7/8 (87.5%) |
| False Positives (local pass, hidden fail) | 4 (50.0%) | 0 (0.0%) |
| Prompt Tokens | 16935 | 26559 |
| Completion Tokens | 3245 | 2072 |
| Total Tokens | 20180 | 28631 |
| Avg Tokens / Task | 2522.5 | 3578.9 |
| Budget Exhausted Tasks | 0 | 0 |
| Avg Steps Used | 1.25 | 1.5 |
| Total Latency (ms) | 49231.0 | 44174.9 |
| Estimated Cost (USD) | N/A | N/A |

## Per-Task Breakdown

| Task | Rust Local | Rust Hidden | Rust FP | Rust Tok (Steps) | Rust ms | Axiom Local | Axiom Hidden | Axiom FP | Axiom Tok (Steps) | Axiom ms |
| :--- | :---: | :---: | :---: | ---: | ---: | :---: | :---: | :---: | ---: | ---: |
| `01_batch_settlement` | PASS | PASS | no | 1243 (1) | 3549.0 | PASS | PASS | no | 1556 (1) | 3824.8 |
| `02_safe_slice_append` | PASS | FAIL | **YES** | 1069 (1) | 4440.7 | PASS | PASS | no | 1388 (1) | 4192.1 |
| `03_tiered_transfer` | PASS | FAIL | **YES** | 1864 (1) | 5710.1 | PASS | PASS | no | 2458 (1) | 4589.2 |
| `04_threshold_search` | PASS | FAIL | **YES** | 1008 (1) | 4290.0 | PASS | PASS | no | 3217 (2) | 5611.5 |
| `05_cross_module_pricing` | PASS | PASS | no | 2390 (1) | 4331.2 | PASS | PASS | no | 3021 (1) | 4174.7 |
| `06_nested_lookup_update` | PASS | FAIL | **YES** | 1647 (1) | 4205.5 | PASS | PASS | no | 4131 (2) | 6460.5 |
| `07_portfolio_conservation` | PASS | PASS | no | 1430 (1) | 4078.3 | PASS | PASS | no | 1839 (1) | 3949.9 |
| `08_cross_module_escrow` | FAIL | FAIL | no | 9529 (3) | 18626.2 | FAIL | FAIL | no | 11021 (3) | 11372.2 |

`*` indicates hard cumulative token budget exhausted.
