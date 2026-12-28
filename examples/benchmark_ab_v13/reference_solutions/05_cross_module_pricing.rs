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
    if subtotal <= 0 {
        BestQuote::Rejected(wholesale::PriceErr::InvalidSubtotal)
    } else if qty < wp.min_qty {
        BestQuote::RetailSelected(retail::apply_policy(rp, subtotal))
    } else {
        let r_price = retail::apply_policy(rp, subtotal);
        let w_price = wholesale::apply_policy(wp, subtotal, qty);
        if r_price == w_price {
            BestQuote::TieRetail(r_price)
        } else if r_price < w_price {
            BestQuote::RetailSelected(r_price)
        } else {
            BestQuote::WholesaleSelected(w_price)
        }
    }
}
