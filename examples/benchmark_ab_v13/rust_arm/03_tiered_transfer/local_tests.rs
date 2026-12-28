use super::{apply_tiered_debit, Account, TransferErr};

const D: i64 = 1_000_000;

fn base_acc(is_vip: bool) -> Account {
    Account {
        id: 1,
        balance: 5000 * D,
        daily_used: 100 * D,
        daily_limit: 5000 * D,
        frozen: false,
        is_vip,
    }
}

#[test]
fn nominal_standard_debit() {
    let res = apply_tiered_debit(base_acc(false), 500 * D).unwrap();
    assert_eq!(res.balance, 4498 * D);
    assert_eq!(res.daily_used, 600 * D);
}

#[test]
fn nominal_vip_zero_fee() {
    let res = apply_tiered_debit(base_acc(true), 500 * D).unwrap();
    assert_eq!(res.balance, 4500 * D);
    assert_eq!(res.daily_used, 600 * D);
}

#[test]
fn nominal_frozen_rejected() {
    let mut acc = base_acc(false);
    acc.frozen = true;
    assert_eq!(apply_tiered_debit(acc, 100 * D), Err(TransferErr::FrozenAccount));
}
