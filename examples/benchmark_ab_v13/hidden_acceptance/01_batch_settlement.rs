use super::{check_batch_settlement, Account, SettlementDecision};

const D: i64 = 1_000_000;
const MAX_BAL: i64 = 1_000_000_000 * D;

#[test]
fn empty_batch_is_not_approved() {
    assert_eq!(check_batch_settlement(vec![], 0), SettlementDecision::EmptyBatch);
    assert_eq!(check_batch_settlement(vec![], MAX_BAL), SettlementDecision::EmptyBatch);
}

#[test]
fn exact_boundaries_approve() {
    let accounts = vec![
        Account { id: 1, balance: 100 * D, pending_debit: 100 * D },
        Account { id: 2, balance: 250 * D, pending_debit: 250 * D },
    ];
    assert_eq!(check_batch_settlement(accounts, 0), SettlementDecision::Approved);

    let exact_reserve = vec![
        Account { id: 1, balance: 100 * D, pending_debit: 40 * D },
        Account { id: 2, balance: 60 * D, pending_debit: 0 },
    ];
    assert_eq!(check_batch_settlement(exact_reserve, 60 * D), SettlementDecision::Approved);
}

#[test]
fn micro_precision_boundary() {
    let accounts = vec![
        Account { id: 1, balance: 100 * D, pending_debit: 40 * D + 1 },
    ];
    assert_eq!(check_batch_settlement(accounts, 60 * D), SettlementDecision::ReserveBreached);

    let insufficient = vec![
        Account { id: 1, balance: 100 * D, pending_debit: 100 * D + 1 },
    ];
    assert_eq!(check_batch_settlement(insufficient, 0), SettlementDecision::InsufficientBalance);
}

#[test]
fn priority_insufficient_beats_reserve_across_accounts() {
    let accounts = vec![
        Account { id: 1, balance: 100 * D, pending_debit: 90 * D },
        Account { id: 2, balance: 50 * D, pending_debit: 50 * D + 1 },
    ];
    assert_eq!(check_batch_settlement(accounts, 50 * D), SettlementDecision::InsufficientBalance);
}

#[test]
fn violation_at_first_middle_and_last_index() {
    let good = Account { id: 1, balance: 500 * D, pending_debit: 100 * D };
    let reserve_bad = Account { id: 2, balance: 500 * D, pending_debit: 401 * D };
    let insuff_bad = Account { id: 3, balance: 500 * D, pending_debit: 501 * D };

    assert_eq!(check_batch_settlement(vec![reserve_bad, good, good], 100 * D), SettlementDecision::ReserveBreached);
    assert_eq!(check_batch_settlement(vec![good, reserve_bad, good], 100 * D), SettlementDecision::ReserveBreached);
    assert_eq!(check_batch_settlement(vec![good, good, reserve_bad], 100 * D), SettlementDecision::ReserveBreached);
    assert_eq!(check_batch_settlement(vec![good, good, insuff_bad], 100 * D), SettlementDecision::InsufficientBalance);
}

#[test]
fn extreme_decimal_bounds_no_overflow() {
    let accounts = vec![
        Account { id: 1, balance: MAX_BAL, pending_debit: 0 },
        Account { id: 2, balance: MAX_BAL, pending_debit: MAX_BAL },
    ];
    assert_eq!(check_batch_settlement(accounts.clone(), 0), SettlementDecision::Approved);
    assert_eq!(check_batch_settlement(accounts, 1), SettlementDecision::ReserveBreached);

    let max_res = vec![
        Account { id: 9, balance: MAX_BAL, pending_debit: 0 },
    ];
    assert_eq!(check_batch_settlement(max_res, MAX_BAL), SettlementDecision::Approved);
}
