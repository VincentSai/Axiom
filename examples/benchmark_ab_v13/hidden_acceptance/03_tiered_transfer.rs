use super::{apply_tiered_debit, Account, TransferErr};

const D: i64 = 1_000_000;
const MAX_CAP: i64 = 1_000_000_000 * D;

fn acc(balance: i64, daily_used: i64, daily_limit: i64, frozen: bool, is_vip: bool) -> Account {
    Account { id: 7, balance, daily_used, daily_limit, frozen, is_vip }
}

#[test]
fn extreme_i64_no_overflow() {
    let a = acc(1000 * D, 0, MAX_CAP, false, false);
    assert_eq!(apply_tiered_debit(a, i64::MAX), Err(TransferErr::DailyLimitExceeded));
    assert_eq!(apply_tiered_debit(a, i64::MIN), Err(TransferErr::NonPositiveAmount));
    assert_eq!(apply_tiered_debit(a, 0), Err(TransferErr::NonPositiveAmount));
    let f = acc(1000 * D, 0, MAX_CAP, true, false);
    assert_eq!(apply_tiered_debit(f, i64::MIN), Err(TransferErr::FrozenAccount));
    assert_eq!(apply_tiered_debit(f, i64::MAX), Err(TransferErr::FrozenAccount));
}

#[test]
fn exact_fee_tier_thresholds() {
    let a = acc(20_000 * D, 0, 20_000 * D, false, false);
    let r1 = apply_tiered_debit(a, 1_000 * D - 1).unwrap();
    assert_eq!(r1.balance, 20_000 * D - (1_000 * D - 1 + 2 * D));
    assert_eq!(r1.daily_used, 1_000 * D - 1);

    let r2 = apply_tiered_debit(a, 1_000 * D).unwrap();
    assert_eq!(r2.balance, 20_000 * D - (1_000 * D + 10 * D));
    assert_eq!(r2.daily_used, 1_000 * D);

    let r3 = apply_tiered_debit(a, 10_000 * D - 1).unwrap();
    assert_eq!(r3.balance, 20_000 * D - (10_000 * D - 1 + 10 * D));

    let r4 = apply_tiered_debit(a, 10_000 * D).unwrap();
    assert_eq!(r4.balance, 20_000 * D - (10_000 * D + 25 * D));

    let vip = acc(20_000 * D, 0, 20_000 * D, false, true);
    let rv = apply_tiered_debit(vip, 10_000 * D).unwrap();
    assert_eq!(rv.balance, 10_000 * D);
}

#[test]
fn daily_limit_and_exact_balance_drain() {
    // Fee does NOT count against daily_used!
    let a = acc(1_010 * D, 500 * D, 1_500 * D, false, false);
    let r = apply_tiered_debit(a, 1_000 * D).unwrap();
    assert_eq!(r.balance, 0);
    assert_eq!(r.daily_used, 1_500 * D);

    // 1 micro short on balance for fee
    let b = acc(1_010 * D - 1, 500 * D, 1_500 * D, false, false);
    assert_eq!(apply_tiered_debit(b, 1_000 * D), Err(TransferErr::InsufficientFunds));

    // daily_used > daily_limit
    let c = acc(500 * D, 600 * D, 500 * D, false, false);
    assert_eq!(apply_tiered_debit(c, 1), Err(TransferErr::DailyLimitExceeded));

    // DailyLimitExceeded beats InsufficientFunds
    let d = acc(1, 0, 100 * D, false, false);
    assert_eq!(apply_tiered_debit(d, 101 * D), Err(TransferErr::DailyLimitExceeded));
}
