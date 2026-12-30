// Reference Rust implementation for T04 (`tiered_fee_cents`).
// Matches the exact ABI emitted by `axiom emit-rust`.

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FeeTier {
    Retail,
    Institutional,
    ZeroFee,
}

pub fn tiered_fee_cents(amount_cents: i64, tier: FeeTier) -> i64 {
    match tier {
        FeeTier::Retail => (amount_cents / 10000) * 251 + ((amount_cents % 10000) * 251) / 10000,
        FeeTier::Institutional => {
            (amount_cents / 10000) * 53 + ((amount_cents % 10000) * 53) / 10000
        }
        FeeTier::ZeroFee => 0,
    }
}
