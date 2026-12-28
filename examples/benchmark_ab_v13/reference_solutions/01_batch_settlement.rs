pub type Decimal = i64;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Account {
    pub id: i64,
    pub balance: Decimal,
    pub pending_debit: Decimal,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SettlementDecision {
    EmptyBatch,
    InsufficientBalance,
    ReserveBreached,
    Approved,
}

pub fn check_batch_settlement(accounts: Vec<Account>, min_reserve: Decimal) -> SettlementDecision {
    if accounts.is_empty() {
        SettlementDecision::EmptyBatch
    } else if accounts.iter().any(|a| a.pending_debit > a.balance) {
        SettlementDecision::InsufficientBalance
    } else if accounts.iter().any(|a| a.balance - a.pending_debit < min_reserve) {
        SettlementDecision::ReserveBreached
    } else {
        SettlementDecision::Approved
    }
}
