pub type Decimal = i64;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Policy {
    pub tier_id: i64,
    pub member_bps: i64,
    pub promo_flat: Decimal,
    pub min_subtotal: Decimal,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PriceErr {
    InvalidSubtotal,
    PromoBelowMinimum,
    CapExceeded,
}

pub fn apply_policy(p: Policy, subtotal: Decimal) -> Decimal {
    let pct = (subtotal * p.member_bps) / 10_000;
    let flat = if subtotal >= p.min_subtotal { p.promo_flat } else { 0 };
    if pct + flat >= subtotal {
        0
    } else {
        subtotal - pct - flat
    }
}
