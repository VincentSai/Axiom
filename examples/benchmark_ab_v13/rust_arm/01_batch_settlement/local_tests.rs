use super::{check_batch_settlement, Account, SettlementDecision};

const D: i64 = 1_000_000;

#[test]
fn nominal_approved() {
    let accounts = vec![
        Account { id: 1, balance: 500 * D, pending_debit: 100 * D },
        Account { id: 2, balance: 300 * D, pending_debit: 50 * D },
    ];
    assert_eq!(check_batch_settlement(accounts, 100 * D), SettlementDecision::Approved);
}

#[test]
fn nominal_insufficient_balance() {
    let accounts = vec![
        Account { id: 1, balance: 100 * D, pending_debit: 150 * D },
    ];
    assert_eq!(check_batch_settlement(accounts, 10 * D), SettlementDecision::InsufficientBalance);
}

#[test]
fn nominal_reserve_breached() {
    let accounts = vec![
        Account { id: 1, balance: 100 * D, pending_debit: 60 * D },
    ];
    assert_eq!(check_batch_settlement(accounts, 50 * D), SettlementDecision::ReserveBreached);
}
