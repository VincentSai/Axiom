# Task 03: Tiered Debit Transfer (`apply_tiered_debit`)

## Business Goal

Apply a debit of `amount` to an `Account` with a tiered flat fee based on VIP status and transfer size, enforcing account invariants, daily limits, and overflow-safe `Decimal` arithmetic across the entire signed 64-bit input range.

## Data Types

- `Decimal`: fixed-point scaled integer (`i64` micros, scale `1_000_000`; `1.0d == 1_000_000`).
- `TransferErr` (enum):
  - `FrozenAccount`
  - `NonPositiveAmount`
  - `DailyLimitExceeded`
  - `BalanceCapExceeded`
  - `InsufficientFunds`
- `Account`:
  - `id: Int` (invariant: `id > 0`)
  - `balance: Decimal` (invariant: `0.0d <= balance <= 1_000_000_000.0d`)
  - `daily_used: Decimal` (invariant: `0.0d <= daily_used <= 1_000_000_000.0d`)
  - `daily_limit: Decimal` (invariant: `0.0d <= daily_limit <= 1_000_000_000.0d`)
  - `frozen: Bool`
  - `is_vip: Bool`

## Function Signature

- Axiom: `fn apply_tiered_debit(acc: Account, amount: Decimal) -> Result<Account, TransferErr>`
- Rust: `pub fn apply_tiered_debit(acc: Account, amount: Decimal) -> Result<Account, TransferErr>`

## Fee Schedule

- If `acc.is_vip` is `true`: `fee = 0.0d`
- Else if `amount >= 10_000.0d`: `fee = 25.0d`
- Else if `amount >= 1_000.0d`: `fee = 10.0d`
- Else: `fee = 2.0d`

## Exact Rules (Strict Priority Order)

1. If `acc.frozen`, return `Err(FrozenAccount)`.
2. Else if `amount <= 0.0d`, return `Err(NonPositiveAmount)`.
3. Else if `amount > 1_000_000_000.0d`, return `Err(DailyLimitExceeded)` (overflow-safe cap guard before any addition).
4. Else if `acc.daily_used > acc.daily_limit` or `amount > acc.daily_limit - acc.daily_used`, return `Err(DailyLimitExceeded)`.
5. Else if `amount > 1_000_000_000.0d - acc.daily_used`, return `Err(BalanceCapExceeded)`.
6. Else if `amount + fee > acc.balance`, return `Err(InsufficientFunds)`.
7. Otherwise return `Ok(next)` where:
   - `next.id == acc.id`
   - `next.balance == acc.balance - (amount + fee)`
   - `next.daily_used == acc.daily_used + amount` (fee does **not** count toward `daily_used`)
   - `next.daily_limit == acc.daily_limit`
   - `next.frozen == acc.frozen`
   - `next.is_vip == acc.is_vip`

## Boundary Semantics

- `amount` may be **any** `i64` value (including `i64::MIN` and `i64::MAX`); the function must never panic or overflow.
- Fee thresholds are exact: `999.999999d` pays `2.0d`; `1_000.0d` pays `10.0d`; `9_999.999999d` pays `10.0d`; `10_000.0d` pays `25.0d`.
- Exact boundary `amount == acc.daily_limit - acc.daily_used` is allowed.
- Exact boundary `amount + fee == acc.balance` is allowed (resulting balance is `0.0d`).
- Notice `daily_used` increments by `amount`, NOT `amount + fee`.
