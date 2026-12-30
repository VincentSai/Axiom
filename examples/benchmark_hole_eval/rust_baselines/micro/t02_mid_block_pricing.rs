// [LOCKED HEADER] Pricing Quote Engine — Mid-Block Hole & Comment Preservation Benchmark
// Evaluates local binding usage (`subtotal`) and lossless comment preservation
// when implementing a mid-block discount expression inside `build_quote`.
//
// Specification:
// - `Decimal` is fixed-point micros (`i64`, scale 1_000_000; i.e. `1.0d == 1_000_000_i64`).
// - Preconditions:
//   * `0 <= unit_price <= 100_000 * 1_000_000` (100,000.0d)
//   * `0 <= qty <= 1000`
// - Compute `discount` from `subtotal = unit_price * qty` and `tier` using exact integer floor division:
//   * `Tier::Standard`   => 0% (`0`)
//   * `Tier::Silver`     => 5% (`(subtotal * 5) / 100`)
//   * `Tier::Gold`       => 15% if `subtotal >= 1_000.0d` (`1_000_000_000_i64`), else 10%
//   * `Tier::Enterprise` => 25% if `subtotal >= 5_000.0d` (`5_000_000_000_i64`), else 15%
// - Postconditions (`Quote` invariants):
//   * `subtotal >= 0`, `0 <= discount <= subtotal`, `final_due == subtotal - discount`.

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
    let discount: Decimal = {
        let _ = (subtotal, tier);
        todo!("implement mid-block discount expression")
    };
    Quote {
        subtotal,
        discount,
        final_due: subtotal - discount,
    }
}

// [LOCKED FOOTER] End of Pricing Quote Engine — Do not alter locked header/footer annotations.
