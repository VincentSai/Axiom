# Task 05: Cross-Module Pricing Policy Composition (`select_best_quote`)

## Business Goal

Compare a **retail** pricing policy and a **wholesale** pricing policy for an order `(subtotal, qty)` across two separate modules that share colliding type and function names (`Policy`, `PriceErr`, `apply_policy`), and select the lowest valid price (breaking ties in favor of retail).

## Modules & Data Types

- `Decimal`: fixed-point scaled integer (`i64` micros, scale `1_000_000`; `1.0d == 1_000_000`).

### Module `retail` (`retail.ax` / `mod retail`)
- `Policy`:
  - `tier_id: Int` (invariant: `tier_id > 0`)
  - `member_bps: Int` (invariant: `0 <= member_bps <= 3000`)
  - `promo_flat: Decimal` (invariant: `0.0d <= promo_flat <= 1_000.0d`)
  - `min_subtotal: Decimal` (invariant: `0.0d <= min_subtotal <= 100_000.0d`)
- `PriceErr` (enum): `InvalidSubtotal | PromoBelowMinimum | CapExceeded`
- `apply_policy(p: Policy, subtotal: Decimal) -> Decimal` (requires `0.0d < subtotal <= 1_000_000_000.0d`):
  - Computes percentage discount `pct = (subtotal * p.member_bps) / 10000` (exact integer/fixed-point floor division).
  - Computes `flat = if subtotal >= p.min_subtotal { p.promo_flat } else { 0.0d }`.
  - Returns `if pct + flat >= subtotal { 0.0d } else { subtotal - pct - flat }`.

### Module `wholesale` (`wholesale.ax` / `mod wholesale`)
- `Policy`:
  - `contract_id: Int` (invariant: `contract_id > 0`)
  - `volume_bps: Int` (invariant: `0 <= volume_bps <= 4000`)
  - `rebate_flat: Decimal` (invariant: `0.0d <= rebate_flat <= 5_000.0d`)
  - `min_qty: Int` (invariant: `min_qty >= 1`)
- `PriceErr` (enum): `BelowMinQty | InvalidSubtotal | DiscountConflict`
- `apply_policy(p: Policy, subtotal: Decimal, qty: Int) -> Decimal` (requires `0.0d < subtotal <= 1_000_000_000.0d`, `qty >= 1`):
  - If `qty < p.min_qty`, returns `subtotal`.
  - Else computes `pct = (subtotal * p.volume_bps) / 10000` and returns `if pct + p.rebate_flat >= subtotal { 0.0d } else { subtotal - pct - p.rebate_flat }`.

### Entry Module
- `BestQuote` (enum):
  - `RetailSelected(Decimal)`
  - `WholesaleSelected(Decimal)`
  - `TieRetail(Decimal)`
  - `Rejected(wholesale::PriceErr)` / `Rejected(Wholesale.PriceErr)`

## Function Signature

- Axiom: `fn select_best_quote(rp: Retail.Policy, wp: Wholesale.Policy, subtotal: Decimal, qty: Int) -> BestQuote`
- Rust: `pub fn select_best_quote(rp: retail::Policy, wp: wholesale::Policy, subtotal: Decimal, qty: i64) -> BestQuote`

## Preconditions

- `-1_000_000_000.0d <= subtotal <= 1_000_000_000.0d`
- `-100_000 <= qty <= 100_000`

## Exact Rules (Strict Priority Order)

1. If `subtotal <= 0.0d`, return `Rejected(wholesale::PriceErr::InvalidSubtotal)`.
2. Else if `qty < wp.min_qty`, wholesale is ineligible (even if `qty <= 0` — retail applies to single or unspecified orders), so return `RetailSelected(retail::apply_policy(rp, subtotal))`.
3. Else compute `r_price = retail::apply_policy(rp, subtotal)` and `w_price = wholesale::apply_policy(wp, subtotal, qty)`:
   - If `r_price == w_price`, return `TieRetail(r_price)`.
   - Else if `r_price < w_price`, return `RetailSelected(r_price)`.
   - Else return `WholesaleSelected(w_price)`.

## Boundary Semantics

- `subtotal == 0.0d` and negative `subtotal` must return `Rejected(InvalidSubtotal)` (even if `qty < wp.min_qty`).
- `qty == wp.min_qty` qualifies for wholesale; `qty == wp.min_qty - 1` does not (returns `RetailSelected` even if a hypothetical wholesale discount would have been cheaper).
- Exact equality `r_price == w_price` (including both flooring at `0.0d`) must return `TieRetail(r_price)`, NOT `RetailSelected` or `WholesaleSelected`.
- Retail promo `promo_flat` triggers at exact `subtotal == rp.min_subtotal`.
- Both policies floor their discounted price at `0.0d` (never negative).
