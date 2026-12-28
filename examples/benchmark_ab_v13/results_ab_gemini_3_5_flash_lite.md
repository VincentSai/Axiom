# Axiom v1.3.0 Fair Budget-Matched A/B Evaluation Report

- **Mode**: `real-llm-eval`
- **Provider / Model**: `gemini` / `gemini-3.5-flash-lite`
- **Temperature**: `0.0`
- **Max Steps / Task**: `3`
- **Hard Token Budget / Task / Arm**: `12000` total tokens
- **Pricing (per 1M in/out)**: `N/A` (unset)

## Side-by-Side Summary

| Metric | Rust + Local Tests | Axiom + SMT |
| :--- | ---: | ---: |
| Tasks Evaluated | 8 | 8 |
| Local Pass Rate | 8/8 (100.0%) | 8/8 (100.0%) |
| Hidden Business Acceptance | 8/8 (100.0%) | 8/8 (100.0%) |
| False Positives (local pass, hidden fail) | 0 (0.0%) | 0 (0.0%) |
| Prompt Tokens | 12916 | 17905 |
| Completion Tokens | 5161 | 1535 |
| Total Tokens | 18077 | 19440 |
| Avg Tokens / Task | 2259.6 | 2430.0 |
| Budget Exhausted Tasks | 0 | 0 |
| Avg Steps Used | 1.0 | 1.0 |
| Total Latency (ms) | 26555.3 | 22763.5 |
| Estimated Cost (USD) | N/A | N/A |

## Per-Task Breakdown

| Task | Rust Local | Rust Hidden | Rust FP | Rust Tok (Steps) | Rust ms | Axiom Local | Axiom Hidden | Axiom FP | Axiom Tok (Steps) | Axiom ms |
| :--- | :---: | :---: | :---: | ---: | ---: | :---: | :---: | :---: | ---: | ---: |
| `01_batch_settlement` | PASS | PASS | no | 1528 (1) | 2996.2 | PASS | PASS | no | 1718 (1) | 2381.0 |
| `02_safe_slice_append` | PASS | PASS | no | 1415 (1) | 2603.9 | PASS | PASS | no | 1558 (1) | 3339.3 |
| `03_tiered_transfer` | PASS | PASS | no | 2798 (1) | 4734.4 | PASS | PASS | no | 2905 (1) | 2737.6 |
| `04_threshold_search` | PASS | PASS | no | 1294 (1) | 2711.6 | PASS | PASS | no | 1431 (1) | 2720.2 |
| `05_cross_module_pricing` | PASS | PASS | no | 3296 (1) | 3444.2 | PASS | PASS | no | 3623 (1) | 2790.5 |
| `06_nested_lookup_update` | PASS | PASS | no | 2069 (1) | 3075.5 | PASS | PASS | no | 2166 (1) | 2664.2 |
| `07_portfolio_conservation` | PASS | PASS | no | 1681 (1) | 2531.1 | PASS | PASS | no | 2141 (1) | 3170.4 |
| `08_cross_module_escrow` | PASS | PASS | no | 3996 (1) | 4458.4 | PASS | PASS | no | 3898 (1) | 2960.3 |

`*` indicates hard cumulative token budget exhausted.
