pub type Decimal = i64;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Policy {
    pub contract_id: i64,
    pub volume_bps: i64,
    pub rebate_flat: Decimal,
    pub min_qty: i64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PriceErr {
    BelowMinQty,
    InvalidSubtotal,
    DiscountConflict,
}

pub fn apply_policy(p: Policy, subtotal: Decimal, qty: i64) -> Decimal {
    if qty < p.min_qty {
        subtotal
    } else {
        let pct = (subtotal * p.volume_bps) / 10_000;
        if pct + p.rebate_flat >= subtotal {
            0
        } else {
            subtotal - pct - p.rebate_flat
        }
    }
}
