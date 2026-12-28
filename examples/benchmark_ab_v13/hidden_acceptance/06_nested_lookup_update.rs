use super::{resolve_and_credit, LookupErr, Wallet};

const D: i64 = 1_000_000;
const MAX_BAL: i64 = 1_000_000_000 * D;

#[test]
fn nested_priority_order() {
    let locked = Wallet { id: 1, balance: 10 * D, locked: true };
    // None beats locked and negative price
    assert_eq!(resolve_and_credit(None, Some(locked), i64::MIN), Ok(None));
    // Some(None) beats wallet=None and locked
    assert_eq!(resolve_and_credit(Some(None), None, i64::MIN), Err(LookupErr::CorruptRecord));
    assert_eq!(resolve_and_credit(Some(None), Some(locked), -1), Err(LookupErr::CorruptRecord));
    // wallet=None beats negative units/price
    assert_eq!(resolve_and_credit(Some(Some(-5)), None, -10), Ok(None));
    // locked beats negative units/price
    assert_eq!(resolve_and_credit(Some(Some(-5)), Some(locked), -10), Err(LookupErr::AccountLocked));
    // negative units or price even if other is 0
    let w = Wallet { id: 2, balance: 0, locked: false };
    assert_eq!(resolve_and_credit(Some(Some(-1)), Some(w), 0), Err(LookupErr::NegativeDelta));
    assert_eq!(resolve_and_credit(Some(Some(0)), Some(w), -1), Err(LookupErr::NegativeDelta));
}

#[test]
fn overflow_safe_extreme_i64() {
    let w = Wallet { id: 3, balance: 0, locked: false };
    assert_eq!(resolve_and_credit(Some(Some(0)), Some(w), i64::MAX), Ok(Some(w)));
    assert_eq!(resolve_and_credit(Some(Some(i64::MAX)), Some(w), 0), Ok(Some(w)));
    assert_eq!(resolve_and_credit(Some(Some(i64::MAX)), Some(w), 1), Err(LookupErr::BalanceOverflow));
    assert_eq!(resolve_and_credit(Some(Some(2)), Some(w), MAX_BAL / 2 + 1), Err(LookupErr::BalanceOverflow));
    assert_eq!(resolve_and_credit(Some(Some(i64::MAX)), Some(w), i64::MAX), Err(LookupErr::BalanceOverflow));
}

#[test]
fn exact_cap_boundary() {
    let w = Wallet { id: 4, balance: MAX_BAL - 10 * D, locked: false };
    assert_eq!(
        resolve_and_credit(Some(Some(2)), Some(w), 5 * D),
        Ok(Some(Wallet { id: 4, balance: MAX_BAL, locked: false }))
    );
    assert_eq!(
        resolve_and_credit(Some(Some(2)), Some(w), 5 * D + 1),
        Err(LookupErr::BalanceOverflow)
    );
    // Floor division edge: (MAX_BAL - w.balance) / 3 == 3_333_333; 3 * 3_333_334 > 10_000_000
    let w2 = Wallet { id: 5, balance: MAX_BAL - 10, locked: false };
    assert_eq!(
        resolve_and_credit(Some(Some(3)), Some(w2), 3),
        Ok(Some(Wallet { id: 5, balance: MAX_BAL - 1, locked: false }))
    );
    assert_eq!(resolve_and_credit(Some(Some(3)), Some(w2), 4), Err(LookupErr::BalanceOverflow));
}
