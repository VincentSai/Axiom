use super::{buyer_book, seller_book, settle_escrow, EscrowErr};

const D: i64 = 1_000_000;
const MAX_BAL: i64 = 1_000_000_000 * D;
const MAX_FEE: i64 = 1_000_000 * D;

#[test]
fn extreme_i64_and_priority_order() {
    let frozen_b = buyer_book::Account { id: 1, available: 0, reserved: 0, frozen: true };
    let inactive_s = seller_book::Account { id: 2, settled: 0, fee_paid: 0, active: false };
    let same_s = seller_book::Account { id: 1, settled: 0, fee_paid: 0, active: false };

    // SameAccount beats InvalidAmount/InvalidFee/Frozen/Inactive
    assert_eq!(settle_escrow(frozen_b, same_s, i64::MIN, i64::MAX), Err(EscrowErr::SameAccount));
    // InvalidAmount beats InvalidFee/Frozen/Inactive
    assert_eq!(settle_escrow(frozen_b, inactive_s, i64::MIN, -1), Err(EscrowErr::InvalidAmount));
    assert_eq!(settle_escrow(frozen_b, inactive_s, i64::MAX, -1), Err(EscrowErr::InvalidAmount));
    assert_eq!(settle_escrow(frozen_b, inactive_s, 0, 0), Err(EscrowErr::InvalidAmount));
    // InvalidFee beats Frozen/Inactive
    assert_eq!(settle_escrow(frozen_b, inactive_s, 100 * D, -1), Err(EscrowErr::InvalidFee));
    assert_eq!(settle_escrow(frozen_b, inactive_s, 100 * D, 100 * D + 1), Err(EscrowErr::InvalidFee));
    assert_eq!(settle_escrow(frozen_b, inactive_s, MAX_BAL, MAX_FEE + 1), Err(EscrowErr::InvalidFee));
    // Frozen beats Inactive
    assert_eq!(
        settle_escrow(frozen_b, inactive_s, 100 * D, 0),
        Err(EscrowErr::BuyerError(buyer_book::Error::Frozen))
    );
    // Inactive beats InsufficientReserved
    let active_empty_b = buyer_book::Account { id: 1, available: 0, reserved: 0, frozen: false };
    assert_eq!(
        settle_escrow(active_empty_b, inactive_s, 100 * D, 0),
        Err(EscrowErr::SellerError(seller_book::Error::Inactive))
    );
}

#[test]
fn cap_checked_on_net_settled_and_fee_separately() {
    let b = buyer_book::Account { id: 1, available: 7 * D, reserved: 100 * D, frozen: false };
    // settled is only 10 below cap; amount=100, fee=90 => net=10 fits EXACTLY!
    let s = seller_book::Account { id: 2, settled: MAX_BAL - 10 * D, fee_paid: MAX_BAL - 90 * D, active: true };
    let st = settle_escrow(b, s, 100 * D, 90 * D).unwrap();
    assert_eq!(st.buyer.available, 7 * D);
    assert_eq!(st.buyer.reserved, 0);
    assert_eq!(st.seller.settled, MAX_BAL);
    assert_eq!(st.seller.fee_paid, MAX_BAL);
    assert_eq!(
        st.buyer.available + st.buyer.reserved + st.seller.settled + st.seller.fee_paid,
        b.available + b.reserved + s.settled + s.fee_paid
    );

    // 1 micro over fee cap (settled fits!)
    let s_fee_full = seller_book::Account { id: 2, settled: 0, fee_paid: MAX_BAL - 10 * D + 1, active: true };
    assert_eq!(
        settle_escrow(b, s_fee_full, 20 * D, 10 * D),
        Err(EscrowErr::SellerError(seller_book::Error::FeeCapExceeded))
    );

    // 1 micro over settled cap (fee fits!)
    let s_settled_full = seller_book::Account { id: 2, settled: MAX_BAL - 10 * D + 1, fee_paid: 0, active: true };
    assert_eq!(
        settle_escrow(b, s_settled_full, 100 * D, 90 * D),
        Err(EscrowErr::SellerError(seller_book::Error::SettledCapExceeded))
    );
}

#[test]
fn fee_equals_amount_all_to_fee_paid() {
    let b = buyer_book::Account { id: 1, available: 10 * D, reserved: 50 * D, frozen: false };
    let s = seller_book::Account { id: 2, settled: MAX_BAL, fee_paid: 0, active: true };
    // net settled is 0 so even MAX_BAL settled succeeds!
    let st = settle_escrow(b, s, 50 * D, 50 * D).unwrap();
    assert_eq!(st.buyer.reserved, 0);
    assert_eq!(st.seller.settled, MAX_BAL);
    assert_eq!(st.seller.fee_paid, 50 * D);
}
