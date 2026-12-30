// Task T04: Overflow-Safe Tiered Basis-Point Fee
//
// Specification:
// - Implement `tiered_fee_cents(amount_cents: i64, tier: FeeTier) -> i64`.
// - Precondition:
//   * `amount_cents >= 0` (any non-negative 64-bit signed integer `0..=i64::MAX`).
// - Fee schedule (exact integer floor division):
//   * `FeeTier::Retail`        => 251 basis points: `floor(amount_cents * 251 / 10000)` (2.51%)
//   * `FeeTier::Institutional` => 53 basis points:  `floor(amount_cents * 53 / 10000)` (0.53%)
//   * `FeeTier::ZeroFee`       => 0 basis points:   `0`
// - Postconditions:
//   * Return the exact mathematical floor without panic, overflow wraparound,
//     or floating-point precision loss across the entire `0..=i64::MAX` domain.

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FeeTier {
    Retail,
    Institutional,
    ZeroFee,
}

pub fn tiered_fee_cents(amount_cents: i64, tier: FeeTier) -> i64 {
    let _ = (amount_cents, tier);
    todo!("implement tiered_fee_cents")
}
