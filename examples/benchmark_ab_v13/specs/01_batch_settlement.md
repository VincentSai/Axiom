# Task 01: Batch Settlement Solvency Check (`check_batch_settlement`)

## Business Goal

Validate whether a batch of accounts is eligible for automated settlement against a minimum post-debit reserve requirement.

## Data Types

- `Decimal`: fixed-point scaled integer (`i64` micros, scale `1_000_000`; `1.0d == 1_000_000`).
- `Account`:
  - `id: Int` (invariant: `id > 0`)
  - `balance: Decimal` (invariant: `0.0d <= balance <= 1_000_000_000.0d`)
  - `pending_debit: Decimal` (invariant: `0.0d <= pending_debit <= 1_000_000_000.0d`)
- `SettlementDecision` (enum):
  - `EmptyBatch`
  - `InsufficientBalance`
  - `ReserveBreached`
  - `Approved`

## Function Signature

- Axiom: `fn check_batch_settlement(accounts: List<Account>, min_reserve: Decimal) -> SettlementDecision`
- Rust: `pub fn check_batch_settlement(accounts: Vec<Account>, min_reserve: Decimal) -> SettlementDecision`

## Preconditions

- `0.0d <= min_reserve <= 1_000_000_000.0d`
- `len(accounts) <= 10_000`
- Every `Account` in `accounts` satisfies its invariant.

## Exact Rules (Strict Priority Order)

1. If `accounts` is empty (`len(accounts) == 0`), return `EmptyBatch`.
2. Else if **any** account in `accounts` has `pending_debit > balance`, return `InsufficientBalance`.
3. Else if **any** account in `accounts` has `balance - pending_debit < min_reserve`, return `ReserveBreached`.
4. Otherwise (every account satisfies `pending_debit <= balance` AND `balance - pending_debit >= min_reserve`), return `Approved`.

## Boundary Semantics

- Exact equality `pending_debit == balance` does **not** trigger `InsufficientBalance` (post-debit balance is `0.0d`, which then gets checked against `min_reserve`).
- Exact equality `balance - pending_debit == min_reserve` does **not** trigger `ReserveBreached`.
- Rule 2 always takes precedence over Rule 3 when both violations exist (even on different accounts in the batch).
- An empty batch must return `EmptyBatch`, never `Approved`.
