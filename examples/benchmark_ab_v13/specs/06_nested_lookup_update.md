# Task 06: Nested Option/Result Lookup and Wallet Credit (`resolve_and_credit`)

## Business Goal

Resolve a two-level optional registry entry (`Option<Option<Int>>`) representing a credit unit count and apply the resulting credit (`units * unit_price`) to an optional `Wallet`, propagating domain errors cleanly and preventing `i64` overflow across the entire signed 64-bit input range.

## Data Types

- `Decimal`: fixed-point scaled integer (`i64` micros, scale `1_000_000`; `1.0d == 1_000_000`).
- `LookupErr` (enum):
  - `CorruptRecord`
  - `AccountLocked`
  - `NegativeDelta`
  - `BalanceOverflow`
- `Wallet`:
  - `id: Int` (invariant: `id > 0`)
  - `balance: Decimal` (invariant: `0.0d <= balance <= 1_000_000_000.0d`)
  - `locked: Bool`

## Function Signature

- Axiom: `fn resolve_and_credit(slot: Option<Option<Int>>, wallet: Option<Wallet>, unit_price: Decimal) -> Result<Option<Wallet>, LookupErr>`
- Rust: `pub fn resolve_and_credit(slot: Option<Option<i64>>, wallet: Option<Wallet>, unit_price: Decimal) -> Result<Option<Wallet>, LookupErr>`

## Exact Rules (Strict Priority Order)

1. If `slot` is `None` (cache miss), return `Ok(None)`.
2. Else if `slot` is `Some(None)` (corrupt/tombstone entry), return `Err(CorruptRecord)`.
3. Else (`slot` is `Some(Some(units))`):
   - If `wallet` is `None`, return `Ok(None)`.
   - Else (`wallet` is `Some(w)`):
     1. If `w.locked`, return `Err(AccountLocked)`.
     2. Else if `units < 0` or `unit_price < 0.0d`, return `Err(NegativeDelta)`.
     3. Else if `units == 0` or `unit_price == 0.0d`, return `Ok(Some(w))` (zero credit, always safe).
     4. Else if `unit_price > (1_000_000_000.0d - w.balance) / units`, return `Err(BalanceOverflow)` (overflow-safe division check before multiplying!).
     5. Otherwise return `Ok(Some(Wallet { id: w.id, balance: w.balance + unit_price * units, locked: w.locked }))`.

## Boundary Semantics

- `units` and `unit_price` may be **any** `i64` values (including `i64::MIN` and `i64::MAX`); the function must never panic or overflow.
- `slot == None` returns `Ok(None)` even when `wallet` is locked or `unit_price` is negative.
- `slot == Some(None)` returns `Err(CorruptRecord)` even when `wallet` is `None` or locked.
- `slot == Some(Some(units))` with `wallet == None` returns `Ok(None)` even when `units < 0` or `unit_price < 0.0d`.
- Exact cap hit (`w.balance + unit_price * units == 1_000_000_000.0d`) succeeds; 1 micro over returns `Err(BalanceOverflow)`.
- Zero credit (`units == 0` with `unit_price == i64::MAX`, or `unit_price == 0` with `units == i64::MAX`) succeeds and leaves `w` unchanged (still fails if `w.locked` or the other operand is negative).
