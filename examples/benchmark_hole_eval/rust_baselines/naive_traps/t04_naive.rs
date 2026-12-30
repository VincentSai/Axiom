// Naive buggy Rust implementation for T04 (`tiered_fee_cents`).
// Demonstrates the False-Positive Trap: passes typical developer local tests,
// but overflows `i64` (panicking in debug / wrapping in release) on `hidden_oracle`.

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FeeTier {
    Retail,
    Institutional,
    ZeroFee,
}

pub fn tiered_fee_cents(amount_cents: i64, tier: FeeTier) -> i64 {
    match tier {
        FeeTier::Retail => (amount_cents * 251) / 10000,
        FeeTier::Institutional => (amount_cents * 53) / 10000,
        FeeTier::ZeroFee => 0,
    }
}
