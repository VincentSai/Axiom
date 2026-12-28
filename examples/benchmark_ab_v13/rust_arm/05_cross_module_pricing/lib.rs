pub type Decimal = i64;

pub mod retail;
pub mod wholesale;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BestQuote {
    RetailSelected(Decimal),
    WholesaleSelected(Decimal),
    TieRetail(Decimal),
    Rejected(wholesale::PriceErr),
}

pub fn select_best_quote(
    rp: retail::Policy,
    wp: wholesale::Policy,
    subtotal: Decimal,
    qty: i64,
) -> BestQuote {
    let _ = (rp, wp, subtotal, qty);
    todo!("implement select_best_quote")
}
