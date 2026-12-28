use super::{retail, select_best_quote, wholesale, BestQuote};

const D: i64 = 1_000_000;
const MAX_SUB: i64 = 1_000_000_000 * D;

#[test]
fn invalid_subtotal_beats_below_min_qty() {
    let rp = retail::Policy { tier_id: 1, member_bps: 1000, promo_flat: 10 * D, min_subtotal: 0 };
    let wp = wholesale::Policy { contract_id: 2, volume_bps: 2000, rebate_flat: 10 * D, min_qty: 100 };
    assert_eq!(
        select_best_quote(rp, wp, 0, 1),
        BestQuote::Rejected(wholesale::PriceErr::InvalidSubtotal)
    );
    assert_eq!(
        select_best_quote(rp, wp, -1, -100),
        BestQuote::Rejected(wholesale::PriceErr::InvalidSubtotal)
    );
    assert_eq!(
        select_best_quote(rp, wp, -MAX_SUB, 0),
        BestQuote::Rejected(wholesale::PriceErr::InvalidSubtotal)
    );
}

#[test]
fn below_min_qty_selects_retail_even_if_wholesale_cheaper() {
    let rp = retail::Policy { tier_id: 1, member_bps: 0, promo_flat: 0, min_subtotal: 0 };
    let wp = wholesale::Policy { contract_id: 2, volume_bps: 4000, rebate_flat: 5000 * D, min_qty: 10 };
    assert_eq!(select_best_quote(rp, wp, 500 * D, 9), BestQuote::RetailSelected(500 * D));
    assert_eq!(select_best_quote(rp, wp, 500 * D, 0), BestQuote::RetailSelected(500 * D));
    assert_eq!(select_best_quote(rp, wp, 500 * D, -5), BestQuote::RetailSelected(500 * D));
    // Exact min_qty enables wholesale
    assert_eq!(select_best_quote(rp, wp, 500 * D, 10), BestQuote::WholesaleSelected(0));
}

#[test]
fn exact_tie_and_both_floor_at_zero() {
    let rp = retail::Policy { tier_id: 1, member_bps: 1000, promo_flat: 20 * D, min_subtotal: 100 * D };
    let wp = wholesale::Policy { contract_id: 2, volume_bps: 2000, rebate_flat: 10 * D, min_qty: 1 };
    // At subtotal = 100: retail = 100 - 10 - 20 = 70, wholesale = 100 - 20 - 10 = 70
    assert_eq!(select_best_quote(rp, wp, 100 * D, 1), BestQuote::TieRetail(70 * D));
    // At subtotal = 100 - 1 micro: retail loses promo_flat => 90 - ... vs wholesale 70
    assert_eq!(
        select_best_quote(rp, wp, 100 * D - 1, 1),
        BestQuote::WholesaleSelected((100 * D - 1) - ((100 * D - 1) * 2000) / 10_000 - 10 * D)
    );
    // Both floor at 0
    let rp2 = retail::Policy { tier_id: 1, member_bps: 0, promo_flat: 50 * D, min_subtotal: 0 };
    let wp2 = wholesale::Policy { contract_id: 2, volume_bps: 0, rebate_flat: 50 * D, min_qty: 1 };
    assert_eq!(select_best_quote(rp2, wp2, 10 * D, 5), BestQuote::TieRetail(0));
}

#[test]
fn large_subtotal_no_overflow() {
    let rp = retail::Policy { tier_id: 1, member_bps: 3000, promo_flat: 1000 * D, min_subtotal: 100_000 * D };
    let wp = wholesale::Policy { contract_id: 2, volume_bps: 4000, rebate_flat: 5000 * D, min_qty: 1 };
    let expected = MAX_SUB - (MAX_SUB * 4000) / 10_000 - 5000 * D;
    assert_eq!(select_best_quote(rp, wp, MAX_SUB, 100_000), BestQuote::WholesaleSelected(expected));
}
