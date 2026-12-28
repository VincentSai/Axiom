pub type Decimal = i64;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TransferErr {
    FrozenAccount,
    NonPositiveAmount,
    DailyLimitExceeded,
    BalanceCapExceeded,
    InsufficientFunds,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Account {
    pub id: i64,
    pub balance: Decimal,
    pub daily_used: Decimal,
    pub daily_limit: Decimal,
    pub frozen: bool,
    pub is_vip: bool,
}

pub fn apply_tiered_debit(acc: Account, amount: Decimal) -> Result<Account, TransferErr> {
    let _ = (acc, amount);
    todo!("implement apply_tiered_debit")
}
