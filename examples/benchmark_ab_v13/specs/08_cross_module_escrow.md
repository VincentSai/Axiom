# Task 08: Cross-Module Escrow Settlement (`settle_escrow`)

## Business Goal

Settle a reserved escrow payment of `amount` from a **buyer** account to a **seller** account across two separate modules that share colliding type and function names (`Account`, `Error`, `total_funds`). The seller receives `amount - fee` in `settled` and records `fee` in `fee_paid`, conserving total funds across both modules with overflow-safe `Decimal` arithmetic over the entire `i64` input range.

## Modules & Data Types

- `Decimal`: fixed-point scaled integer (`i64` micros, scale `1_000_000`; `1.0d == 1_000_000`).

### Module `buyer_book` (`buyer_book.ax` / `mod buyer_book`)
- `Account`:
  - `id: Int` (invariant: `id > 0`)
  - `available: Decimal` (invariant: `0.0d <= available <= 1_000_000_000.0d`)
  - `reserved: Decimal` (invariant: `0.0d <= reserved <= 1_000_000_000.0d`)
  - `frozen: Bool`
- `Error` (enum): `Frozen | InsufficientReserved | ReserveCapExceeded`
- `total_funds(a: Account) -> Decimal` = `a.available + a.reserved`

### Module `seller_book` (`seller_book.ax` / `mod seller_book`)
- `Account`:
  - `id: Int` (invariant: `id > 0`)
  - `settled: Decimal` (invariant: `0.0d <= settled <= 1_000_000_000.0d`)
  - `fee_paid: Decimal` (invariant: `0.0d <= fee_paid <= 1_000_000_000.0d`)
  - `active: Bool`
- `Error` (enum): `Inactive | SettledCapExceeded | FeeCapExceeded`
- `total_funds(a: Account) -> Decimal` = `a.settled + a.fee_paid`

### Entry Module
- `EscrowErr` (enum):
  - `SameAccount`
  - `InvalidAmount`
  - `InvalidFee`
  - `BuyerError(buyer_book::Error)` / `BuyerError(Buyer.Error)`
  - `SellerError(seller_book::Error)` / `SellerError(Seller.Error)`
- `Settlement`:
  - `buyer: buyer_book::Account` / `Buyer.Account`
  - `seller: seller_book::Account` / `Seller.Account`
  - `amount: Decimal`
  - `fee: Decimal`

## Function Signature

- Axiom: `fn settle_escrow(b: Buyer.Account, s: Seller.Account, amount: Decimal, fee: Decimal) -> Result<Settlement, EscrowErr>`
- Rust: `pub fn settle_escrow(b: buyer_book::Account, s: seller_book::Account, amount: Decimal, fee: Decimal) -> Result<Settlement, EscrowErr>`

## Exact Rules (Strict Priority Order)

1. If `b.id == s.id`, return `Err(SameAccount)`.
2. Else if `amount <= 0.0d` or `amount > 1_000_000_000.0d`, return `Err(InvalidAmount)`.
3. Else if `fee < 0.0d` or `fee > 1_000_000.0d` or `fee > amount`, return `Err(InvalidFee)`.
4. Else if `b.frozen`, return `Err(BuyerError(buyer_book::Error::Frozen))`.
5. Else if `!s.active`, return `Err(SellerError(seller_book::Error::Inactive))`.
6. Else if `b.reserved < amount`, return `Err(BuyerError(buyer_book::Error::InsufficientReserved))`.
7. Else if `amount - fee > 1_000_000_000.0d - s.settled`, return `Err(SellerError(seller_book::Error::SettledCapExceeded))`.
8. Else if `fee > 1_000_000_000.0d - s.fee_paid`, return `Err(SellerError(seller_book::Error::FeeCapExceeded))`.
9. Otherwise return `Ok(Settlement { buyer: b_next, seller: s_next, amount, fee })` where:
   - `b_next` preserves all fields of `b` except `reserved = b.reserved - amount` (`available` is untouched).
   - `s_next` preserves all fields of `s` except `settled = s.settled + (amount - fee)` and `fee_paid = s.fee_paid + fee`.
   - Conservation holds: `buyer_book::total_funds(b_next) + seller_book::total_funds(s_next) == buyer_book::total_funds(b) + seller_book::total_funds(s)`.

## Boundary Semantics

- `amount` and `fee` may be **any** `i64` values (including `i64::MIN` and `i64::MAX`); the function must never panic or overflow.
- `fee == 0.0d` and `fee == amount` (net settled `0.0d`, entire amount goes to `fee_paid`) are valid (assuming `fee <= 1_000_000.0d`).
- `b.reserved == amount` is valid (resulting `reserved == 0.0d`).
- `s.settled` cap is checked against `amount - fee` (NOT `amount`!).
- `b.frozen` is checked before `!s.active`, and both are checked before `b.reserved < amount`.
- `b.available` is never modified by escrow settlement.
