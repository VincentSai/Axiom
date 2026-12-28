use super::{resolve_and_credit, LookupErr, Wallet};

const D: i64 = 1_000_000;

#[test]
fn nominal_credit() {
    let w = Wallet { id: 1, balance: 100 * D, locked: false };
    let res = resolve_and_credit(Some(Some(3)), Some(w), 25 * D);
    assert_eq!(res, Ok(Some(Wallet { id: 1, balance: 175 * D, locked: false })));
}

#[test]
fn nominal_cache_miss() {
    let w = Wallet { id: 1, balance: 100 * D, locked: false };
    assert_eq!(resolve_and_credit(None, Some(w), 25 * D), Ok(None));
}

#[test]
fn nominal_corrupt_record() {
    let w = Wallet { id: 1, balance: 100 * D, locked: false };
    assert_eq!(resolve_and_credit(Some(None), Some(w), 25 * D), Err(LookupErr::CorruptRecord));
}
