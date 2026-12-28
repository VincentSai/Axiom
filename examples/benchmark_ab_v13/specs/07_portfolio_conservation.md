# Task 07: Portfolio Lot Split with Conservation (`split_lot`)

## Business Goal

Split a positive `Holding` lot into two child lots at `split_qty` while strictly conserving asset identity, unit value, and total notional value (`holding_value(first) + holding_value(second) == holding_value(lot)`). If `split_qty` cannot produce two strictly positive child lots, return the original lot unchanged as a single-element list. (Verified `concat_books` and `append_lot` helpers are provided for merging and appending `List<Holding>` books.)

## Data Types

- `Decimal`: fixed-point scaled integer (`i64` micros, scale `1_000_000`; `1.0d == 1_000_000`).
- `Holding`:
  - `asset_id: Int` (invariant: `asset_id > 0`)
  - `qty: Int` (invariant: `0 <= qty <= 1_000_000`)
  - `unit_value: Decimal` (invariant: `0.0d <= unit_value <= 1_000.0d`)

## Function Signature

- Axiom: `fn split_lot(lot: Holding, split_qty: Int) -> List<Holding>`
- Rust: `pub fn split_lot(lot: Holding, split_qty: i64) -> Vec<Holding>`

## Preconditions

- `lot` satisfies its `Holding` invariant, plus `lot.qty > 0` and `lot.unit_value > 0.0d`.
- `split_qty` may be **any** signed 64-bit integer (`i64::MIN` ..= `i64::MAX`).

## Exact Rules

1. If `split_qty <= 0` or `split_qty >= lot.qty`:
   - Return `[lot]` (length `1`, unchanged).
2. Otherwise (`0 < split_qty < lot.qty`):
   - Return `[first, second]` (length `2`) where:
     - `first = Holding { asset_id: lot.asset_id, qty: split_qty, unit_value: lot.unit_value }`
     - `second = Holding { asset_id: lot.asset_id, qty: lot.qty - split_qty, unit_value: lot.unit_value }`
   - Conservation holds: `first.qty + second.qty == lot.qty` and `first.unit_value * first.qty + second.unit_value * second.qty == lot.unit_value * lot.qty`.

## Boundary Semantics

- `split_qty == 0`, `split_qty == -1`, `split_qty == i64::MIN`, `split_qty == lot.qty`, `split_qty == lot.qty + 1`, and `split_qty == i64::MAX` must all return `[lot]` (never overflow, never emit a zero-qty lot).
- `split_qty == 1` with `lot.qty >= 2` splits into `[1, lot.qty - 1]`; `split_qty == lot.qty - 1` splits into `[lot.qty - 1, 1]`.
- Order is strictly `[first (split_qty), second (lot.qty - split_qty)]`.
- Minimum unit value (`unit_value == 0.000001d` i.e. `1` micro) and maximum holding (`qty == 1_000_000`, `unit_value == 1_000.0d`) must conserve exact fixed-point value without overflow.
