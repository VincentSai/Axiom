> **OFFLINE PROMPT COMPARISON ONLY — ZERO LLM API CALLS (EST. TOKENS = ceil(chars / 4))**

# Offline `HoleTask` v2 vs v3 Prompt & `repair_hint` Comparison

- **Timestamp (UTC)**: `2026-12-30T15:48:12.252661+00:00`
- **Axiom Binary**: `d:\Workspace\Axiom\target\release\axiom.exe`
- **Network / LLM API Calls**: `0`
- **Token Metric Note**: `~tok` values are heuristic `ceil(chars / 4)` estimates (system + user combined). They are **not** provider-billed token counts and cannot replace a controlled live LLM run for accuracy/pass-rate conclusions.

## Why This Comparison Exists

`examples/benchmark_ab_v13/run_ab.py` currently sends the full `.ax` source files (plus `specs/<id>.md`) and patches `?hole` directly before running `axiom verify --strict --json`. It does **not** invoke `axiom extract-holes` (`HoleTask` v3 `doc_comment` extraction and reachable-helper pruning) or `axiom pool submit --json` (structured `error_kind` + single-line `repair_hint`). Simply re-running `run_ab.py` on `v1.3.2` therefore cannot isolate `HoleTask` v3's contribution.

## Aggregate Summary (System + User Prompt Size)

| Pack | Tasks | Full-File (`run_ab.py`) | `HoleTask` v2 (reconstructed) | `HoleTask` v3 (actual) | v3 vs Full-File | v3 vs v2 | Helpers (v2 → v3) | Tasks w/ `doc_comment` |
| :--- | :---: | ---: | ---: | ---: | ---: | ---: | :---: | :---: |
| `ab_v13` | 8 | 53,016 ch (~13,257) | 29,446 ch (~7,365) | 30,989 ch (~7,751) | -41.5% | +5.2% | 6 → 5 (-1) | 8/8 |
| `llm15` | 15 | 37,818 ch (~9,460) | 32,694 ch (~8,179) | 38,271 ch (~9,571) | +1.2% | +17.1% | 1 → 0 (-1) | 15/15 |

## Per-Task Breakdown: `ab_v13`

| Task | Multi | Full-File (ch / ~tok) | v2 (ch / ~tok) | v3 (ch / ~tok) | v3 vs Full | v3 vs v2 | Helpers (v2→v3) | `doc` |
| :--- | :---: | ---: | ---: | ---: | ---: | ---: | :---: | :---: |
| `01_batch_settlement` | no | 5,118 / ~1,280 | 2,963 / ~741 | 3,231 / ~808 | -36.9% | +9.0% | 0→0 | yes |
| `02_safe_slice_append` | no | 4,158 / ~1,040 | 2,333 / ~584 | 2,601 / ~651 | -37.4% | +11.5% | 0→0 | yes |
| `03_tiered_transfer` | no | 7,300 / ~1,825 | 4,226 / ~1,057 | 4,533 / ~1,134 | -37.9% | +7.3% | 1→1 | yes |
| `04_threshold_search` | no | 4,437 / ~1,110 | 2,513 / ~629 | 2,789 / ~698 | -37.1% | +11.0% | 0→0 | yes |
| `05_cross_module_pricing` | yes | 9,815 / ~2,454 | 5,580 / ~1,395 | 5,175 / ~1,294 | -47.3% | -7.3% | 3→2 | yes |
| `06_nested_lookup_update` | no | 6,319 / ~1,580 | 2,930 / ~733 | 3,212 / ~803 | -49.2% | +9.6% | 0→0 | yes |
| `07_portfolio_conservation` | no | 6,030 / ~1,508 | 3,251 / ~813 | 3,531 / ~883 | -41.4% | +8.6% | 2→2 | yes |
| `08_cross_module_escrow` | yes | 9,839 / ~2,460 | 5,650 / ~1,413 | 5,917 / ~1,480 | -39.9% | +4.7% | 0→0 | yes |

## Per-Task Breakdown: `llm15`

| Task | Multi | Full-File (ch / ~tok) | v2 (ch / ~tok) | v3 (ch / ~tok) | v3 vs Full | v3 vs v2 | Helpers (v2→v3) | `doc` |
| :--- | :---: | ---: | ---: | ---: | ---: | ---: | :---: | :---: |
| `01_abs_i64` | no | 2,081 / ~521 | 1,813 / ~454 | 2,160 / ~540 | +3.8% | +19.1% | 0→0 | yes |
| `02_clamp_range` | no | 2,218 / ~555 | 1,971 / ~493 | 2,290 / ~573 | +3.2% | +16.2% | 0→0 | yes |
| `03_safe_divide` | no | 2,352 / ~588 | 2,039 / ~510 | 2,396 / ~599 | +1.9% | +17.5% | 0→0 | yes |
| `04_max3` | no | 1,997 / ~500 | 1,842 / ~461 | 2,156 / ~539 | +8.0% | +17.0% | 0→0 | yes |
| `05_saturating_sub_nonneg` | no | 2,247 / ~562 | 1,930 / ~483 | 2,279 / ~570 | +1.4% | +18.1% | 0→0 | yes |
| `06_decimal_discount` | no | 2,306 / ~577 | 1,963 / ~491 | 2,354 / ~589 | +2.1% | +19.9% | 0→0 | yes |
| `07_account_deposit` | no | 2,367 / ~592 | 2,102 / ~526 | 2,475 / ~619 | +4.6% | +17.7% | 0→0 | yes |
| `08_account_transfer_fee` | no | 2,948 / ~737 | 2,632 / ~658 | 3,020 / ~755 | +2.4% | +14.7% | 0→0 | yes |
| `09_nested_order_invariant` | no | 2,700 / ~675 | 2,309 / ~578 | 2,679 / ~670 | -0.8% | +16.0% | 0→0 | yes |
| `10_ghost_spec_balance` | no | 2,568 / ~642 | 2,364 / ~591 | 2,729 / ~683 | +6.3% | +15.4% | 0→0 | yes |
| `11_enum_state_transition` | no | 3,456 / ~864 | 3,050 / ~763 | 3,464 / ~866 | +0.2% | +13.6% | 0→0 | yes |
| `12_enum_payload_refund` | no | 2,617 / ~655 | 2,255 / ~564 | 2,635 / ~659 | +0.7% | +16.9% | 0→0 | yes |
| `13_effectful_ledger_guard` | no | 3,282 / ~821 | 2,544 / ~636 | 2,840 / ~710 | -13.5% | +11.6% | 1→0 | yes |
| `14_overflow_safe_midpoint` | no | 2,261 / ~566 | 1,837 / ~460 | 2,299 / ~575 | +1.7% | +25.1% | 0→0 | yes |
| `15_piecewise_tax_bracket` | no | 2,418 / ~605 | 2,043 / ~511 | 2,495 / ~624 | +3.2% | +22.1% | 0→0 | yes |

## Prompt Excerpt Comparison: `08_cross_module_escrow` (Largest Multi-File Task)

Full-file user prompt: **9,839 chars** (incl. system prompt) vs. `HoleTask` v2: **5,650 chars** vs. `HoleTask` v3: **5,917 chars** (`-39.9%` vs. full-file, `+4.7%` vs. v2; helpers `0 → 0`).

### `HoleTask` v2 (Reconstructed — Unpruned Helpers, No `doc_comment`)
```text
You are an expert formal verification coding agent writing pure expressions in the Axiom language.

Target Function: settle_escrow
Target Hole: ?cross_module_escrow_impl
Return Type: Result<Settlement, EscrowErr>
Allowed Effects: []

Parameters:
  - b: buyer_book__Account
  - s: seller_book__Account
  - amount: Decimal
  - fee: Decimal

Type Invariants:
  buyer_book__Account:
    - id > 0
    - available >= 0.000000d
    - available <= 1000000000.000000d
    - reserved >= 0.000000d
    - reserved <= 1000000000.000000d
  seller_book__Account:
    - id > 0
    - settled >= 0.000000d
    - settled <= 1000000000.000000d
    - fee_paid >= 0.000000d
    - fee_paid <= 1000000000.000000d

Type Definitions:
  [record] type buyer_book__Account = { id: Int, available: Decimal, reserved: Decimal, frozen: Bool }
  [record] type seller_book__Account = { id: Int, settled: Decimal, fee_paid: Decimal, active: Bool }
  [record] type Settlement = { buyer: buyer_book__Account, seller: seller_book__Account, amount: Decimal, fee: Decimal }
  [enum] type EscrowErr = | SameAccount | InvalidAmount | InvalidFee | BuyerError(err: buyer_book__Error) | SellerError(err: seller_book__Error)
  [enum] type buyer_book__Error = | Frozen | InsufficientReserved | ReserveCapExceeded
  [enum] type seller_book__Error = | Inactive | SettledCapExceeded | FeeCapExceeded
...
```

### `HoleTask` v3 (Actual `axiom extract-holes` Output)
```text
You are an expert formal verification coding agent writing pure expressions in the Axiom language.

Target Function: settle_escrow
Target Hole: ?cross_module_escrow_impl
Return Type: Result<Settlement, EscrowErr>
Allowed Effects: []

Specification / Doc Comment:
  Task 08: Cross-Module Escrow Settlement

Parameters:
  - b: buyer_book__Account
  - s: seller_book__Account
  - amount: Decimal
  - fee: Decimal

Type Invariants:
  buyer_book__Account:
    - id > 0
    - available >= 0.000000d
    - available <= 1000000000.000000d
    - reserved >= 0.000000d
    - reserved <= 1000000000.000000d
  seller_book__Account:
    - id > 0
    - settled >= 0.000000d
    - settled <= 1000000000.000000d
    - fee_paid >= 0.000000d
    - fee_paid <= 1000000000.000000d

Type Definitions:
  [record] type buyer_book__Account = { id: Int, available: Decimal, reserved: Decimal, frozen: Bool }
  [record] type seller_book__Account = { id: Int, settled: Decimal, fee_paid: Decimal, active: Bool }
  [record] type Settlement = { buyer: buyer_book__Account, seller: seller_book__Account, amount: Decimal, fee: Decimal }
...
```

## Offline `axiom pool submit --json` `repair_hint` Probe

Executed directly against temporary copies of `examples/benchmark_llm/tasks/*.ax` with zero LLM calls:

| Trap | Hole | Candidate | `error_kind` | Raw `reason` (v2-style) | v1.3.2 `repair_hint` |
| :--- | :--- | :--- | :--- | :--- | :--- |
| `if_then_else_syntax` | `?abs_i64_impl` | `if x < 0 then -x else x` | `parse_error` | could not parse Axiom source: expected `{` after `if` condition (Axiom uses `if cond { a } else { b }`, not `then`) at line 1, column 10 | Pure `if` expressions require braces and an `else` branch: `if cond { a } else { b }` (never `if ... then ...`). |
| `rust_match_guard` | `?abs_i64_impl` | `match x { _ if x < 0 => -x, _ => x }` | `parse_error` | could not parse Axiom source: expected `=>` at line 1, column 13 | Axiom does not support `match` guards (`Pat if cond =>`); put `if cond { ... } else { ... }` inside the match arm body. |
| `record_destructure_in_match` | `?account_deposit_impl` | `match acc { Account { id, balance } => acc }` | `parse_error` | could not parse Axiom source: record pattern destructuring (`Type { field }`) is not supported in `match`; access record fields directly with dot syntax (e.g. `v.field`) at line 1, column 21 | Axiom does not support record destructuring in `match`; access fields with dot syntax (`v.field`). |
| `decimal_int_mixed_add` | `?account_deposit_impl` | `Account { id: acc.id, balance: acc.balance + 1 }` | `type_error` | type error: in `deposit`: Type error in function `deposit`: cannot apply `Add` between `Decimal` and `Int`: Decimal and Int may only be mixed with Multiply or Divide | Use the `d` suffix for Decimal literals (e.g. `0.0d`); never mix Decimal with Float, and only use `*`/`/` (or `mul_div_floor(a, b, c)`) between Decimal and Int. |

## Recommended Next Decision

- **Zero-cost finding**: Inspect the `v3 vs v2` column and `repair_hint` probe table above to decide whether a paid live v2 vs v3 A/B run is justified (especially on smaller models prone to syntax/match-guard errors, or repositories with many unrelated helper functions where reachable-helper pruning dominates).
- To measure real `pass@1` / token-billing impact later, wire a separate runner arm using `axiom extract-holes` + `axiom pool submit --json` so `run_ab.py`'s existing baseline results remain directly comparable.
