# Axiom v1.3.0 Complex A/B Benchmark Task Pack (`examples/benchmark_ab_v13`)

8 realistic, multi-constraint business tasks exercising Axiom v1.3.0 features with identical natural-language specifications shared by the **Rust + local unit tests** arm and the **Axiom + SMT** arm, graded against an independent **hidden business acceptance suite**.

## Layout & Isolation

- `tasks.json` — manifest describing all 8 tasks, paths, hole IDs, exported signatures, and module shim metadata for multi-file tasks (`05_cross_module_pricing`, `08_cross_module_escrow`).
- `specs/<id>.md` — identical natural-language specification shared by both arms (zero leakage of reference solutions or hidden tests).
- `rust_arm/<id>/` — unimplemented `todo!()` Rust templates (+ matching submodules for tasks 05 & 08) and representative nominal local tests (`local_tests.rs`).
- `axiom_arm/<id>/` — unimplemented `?hole` Axiom templates (+ matching imported modules for tasks 05 & 08).
- `hidden_acceptance/<id>.rs` — independent Rust acceptance test harness compiling cleanly against BOTH the Rust arm output AND `axiom emit-rust` output (with `-C debug-assertions=yes`). Never exposed to evaluated agents or repair loops.
- `reference_solutions/` — reference Rust files and Axiom hole expressions used **only** by `validate_pack.py` and `run_ab.py --dry-run-plumbing`.
- `validate_pack.py` — stdlib-only validator checking fail-closed templates, strict + contract-strength Axiom verification, Rust transpilation, and hidden acceptance pass rates.
- `run_ab.py` — stdlib-only fair budget-matched A/B evaluation runner comparing Rust + local tests vs. Axiom + SMT under identical model, temperature, spec, retry steps, and hard cumulative total-token budgets.
- `test_run_ab.py` — unit and integration test suite for `run_ab.py` (provider token parsing, secret redaction, budget cutoff, false-positive detection, multi-file grading, and SMT obligation feedback).
- `compare_v2_v3_offline.py` — zero-API-cost offline comparator measuring exact full-file (`run_ab.py`) vs. reconstructed `HoleTask` v2 vs. actual `HoleTask` v3 prompt sizes, helper pruning, and `axiom pool submit --json` `repair_hint` output (report: [`OFFLINE_V2_V3_PROMPT_COMPARISON.md`](OFFLINE_V2_V3_PROMPT_COMPARISON.md)).

> **Methodological Note:** `run_ab.py` currently feeds full `.ax` files and calls `axiom verify --strict --json` directly, so re-running it on `v1.3.2` does not measure `HoleTask` v3 context pruning or `pool submit` `repair_hint`s. Run `python examples/benchmark_ab_v13/compare_v2_v3_offline.py --pack all --write-report` first with zero API spend.

## Validation

```powershell
python examples/benchmark_ab_v13/validate_pack.py
```

## Running the Harness Tests

```powershell
python examples/benchmark_ab_v13/test_run_ab.py
```

## Running Fair Budget-Matched A/B Evaluations (`run_ab.py`)

`run_ab.py` refuses mock/fake providers by default and reads API keys strictly from environment variables (never printed, logged, or written to outputs).

### Offline Plumbing Check (Not Real LLM Scores)

```powershell
python examples/benchmark_ab_v13/run_ab.py --dry-run-plumbing --axiom-bin d:\Workspace\Axiom\target\release\axiom.exe --task 01_batch_settlement
```

### Real Evaluation — Gemini

```powershell
$env:GEMINI_API_KEY = "<your-key>" # or GOOGLE_API_KEY
python examples/benchmark_ab_v13/run_ab.py `
  --provider gemini `
  --model gemini-2.5-flash `
  --temperature 0.0 `
  --max-steps 3 `
  --max-total-tokens 12000 `
  --price-in-per-1m 0.15 `
  --price-out-per-1m 0.60 `
  --out-json ab_results_gemini.json `
  --out-md ab_report_gemini.md
```

### Real Evaluation — OpenAI / OpenAI-Compatible

```powershell
$env:OPENAI_API_KEY = "<your-key>"
python examples/benchmark_ab_v13/run_ab.py `
  --provider openai `
  --model gpt-4o-mini `
  --temperature 0.0 `
  --max-steps 3 `
  --max-total-tokens 12000 `
  --out-json ab_results_openai.json `
  --out-md ab_report_openai.md
```

For custom OpenAI-compatible servers, pass `--provider openai-compat --base-url <url>` (and optional `--api-key-env <ENV_VAR>`).

### Key Flags & Outputs

- `--max-steps <n>` (default `3`): shared retry cap per task per arm.
- `--max-total-tokens <n>` (default `12000`): hard cumulative total-token budget per task per arm; stops deterministically before issuing another request once reached or exceeded.
- `--price-in-per-1m` / `--price-out-per-1m`: optional USD per 1M token prices for clearly labeled estimated cost (`N/A` if unset).
- `--task <id>`: repeatable filter to evaluate specific task ID(s).
- `--out-json <path>` / `--out-md <path>`: emit structured JSON records (including per-step token/latency/feedback logs) and a side-by-side Markdown report highlighting local pass rate, hidden business acceptance rate, and **false positives** (`local_pass == true && hidden_pass == false`).

## Live Evaluation Results (`v1.3.0`)

Full side-by-side analysis, case studies, and methodological limitations: [`REPORT.md`](REPORT.md).

| Model | Provider | Arm | Local Pass | Hidden Acceptance | False Positives | Total Tokens (In / Out) | Total Latency | Raw Artifacts |
| :--- | :--- | :--- | ---: | ---: | ---: | ---: | ---: | :--- |
| `gemini-3.5-flash-lite` | `gemini` | Rust + tests | 8/8 (100.0%) | 8/8 (100.0%) | 0 (0.0%) | 18,077 (12,916 / 5,161) | 26,555.3 ms | [JSON](results_ab_gemini_3_5_flash_lite.json) / [MD](results_ab_gemini_3_5_flash_lite.md) |
| `gemini-3.5-flash-lite` | `gemini` | Axiom + SMT | 8/8 (100.0%) | 8/8 (100.0%) | 0 (0.0%) | 19,440 (17,905 / 1,535) | 22,763.5 ms | [JSON](results_ab_gemini_3_5_flash_lite.json) / [MD](results_ab_gemini_3_5_flash_lite.md) |
| `gpt-4o-mini` | `openai-compat` | Rust + tests | 7/8 (87.5%) | 3/8 (37.5%) | 4 (50.0%) | 20,180 (16,935 / 3,245) | 49,231.0 ms | [JSON](results_ab_gpt_4o_mini_chatanywhere.json) / [MD](results_ab_gpt_4o_mini_chatanywhere.md) |
| `gpt-4o-mini` | `openai-compat` | Axiom + SMT | 7/8 (87.5%) | 7/8 (87.5%) | 0 (0.0%) | 28,631 (26,559 / 2,072) | 44,174.9 ms | [JSON](results_ab_gpt_4o_mini_chatanywhere.json) / [MD](results_ab_gpt_4o_mini_chatanywhere.md) |
