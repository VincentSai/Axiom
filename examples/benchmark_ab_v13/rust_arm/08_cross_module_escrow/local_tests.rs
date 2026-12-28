use super::{buyer_book, seller_book, settle_escrow, EscrowErr};

const D: i64 = 1_000_000;

#[test]
fn nominal_settlement() {
    let b = buyer_book::Account { id: 1, available: 500 * D, reserved: 200 * D, frozen: false };
    let s = seller_book::Account { id: 2, settled: 100 * D, fee_paid: 5 * D, active: true };
    let st = settle_escrow(b, s, 100 * D, 3 * D).unwrap();
    assert_eq!(st.buyer.available, 500 * D);
    assert_eq!(st.buyer.reserved, 100 * D);
    assert_eq!(st.seller.settled, 197 * D);
    assert_eq!(st.seller.fee_paid, 8 * D);
}

#[test]
fn nominal_same_account_rejected() {
    let b = buyer_book::Account { id: 5, available: 0, reserved: 200 * D, frozen: false };
    let s = seller_book::Account { id: 5, settled: 0, fee_paid: 0, active: true };
    assert_eq!(settle_escrow(b, s, 100 * D, 1 * D), Err(EscrowErr::SameAccount));
}

#[test]
fn nominal_frozen_buyer_rejected() {
    let b = buyer_book::Account { id: 1, available: 0, reserved: 200 * D, frozen: true };
    let s = seller_book::Account { id: 2, settled: 0, fee_paid: 0, active: true };
    assert_eq!(
        settle_escrow(b, s, 100 * D, 1 * D),
        Err(EscrowErr::BuyerError(buyer_book::Error::Frozen))
    );
}
