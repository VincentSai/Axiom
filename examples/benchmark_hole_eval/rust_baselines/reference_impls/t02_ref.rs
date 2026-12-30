// [LOCKED HEADER] Pricing Quote Engine — Mid-Block Hole & Comment Preservation Benchmark
// Reference Rust implementation for T02 (`build_quote`).
// Matches the exact ABI emitted by `axiom emit-rust`.

pub type Decimal = i64;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tier {
    Standard,
    Silver,
    Gold,
    Enterprise,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quote {
    pub subtotal: Decimal,
    pub discount: Decimal,
    pub final_due: Decimal,
}

pub fn build_quote(unit_price: Decimal, qty: i64, tier: Tier) -> Quote {
    let subtotal = unit_price * qty;
    let discount = match tier {
        Tier::Standard => 0,
        Tier::Silver => (subtotal * 5) / 100,
        Tier::Gold => {
            if subtotal >= 1_000_000_000_i64 {
                (subtotal * 15) / 100
            } else {
                (subtotal * 10) / 100
            }
        }
        Tier::Enterprise => {
            if subtotal >= 5_000_000_000_i64 {
                (subtotal * 25) / 100
            } else {
                (subtotal * 15) / 100
            }
        }
    };
    Quote {
        subtotal,
        discount,
        final_due: subtotal - discount,
    }
}

// [LOCKED FOOTER] End of Pricing Quote Engine — Do not alter locked header/footer annotations.
