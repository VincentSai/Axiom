use super::{retail, select_best_quote, wholesale, BestQuote};

const D: i64 = 1_000_000;

#[test]
fn nominal_wholesale_wins() {
    let rp = retail::Policy { tier_id: 1, member_bps: 1000, promo_flat: 5 * D, min_subtotal: 100 * D };
    let wp = wholesale::Policy { contract_id: 2, volume_bps: 2000, rebate_flat: 10 * D, min_qty: 5 };
    assert_eq!(select_best_quote(rp, wp, 200 * D, 10), BestQuote::WholesaleSelected(150 * D));
}

#[test]
fn nominal_retail_wins() {
    let rp = retail::Policy { tier_id: 1, member_bps: 2000, promo_flat: 50 * D, min_subtotal: 100 * D };
    let wp = wholesale::Policy { contract_id: 2, volume_bps: 500, rebate_flat: 0, min_qty: 5 };
    assert_eq!(select_best_quote(rp, wp, 200 * D, 10), BestQuote::RetailSelected(110 * D));
}

#[test]
fn nominal_invalid_subtotal() {
    let rp = retail::Policy { tier_id: 1, member_bps: 0, promo_flat: 0, min_subtotal: 0 };
    let wp = wholesale::Policy { contract_id: 2, volume_bps: 0, rebate_flat: 0, min_qty: 5 };
    assert_eq!(
        select_best_quote(rp, wp, 0, 10),
        BestQuote::Rejected(wholesale::PriceErr::InvalidSubtotal)
    );
}
