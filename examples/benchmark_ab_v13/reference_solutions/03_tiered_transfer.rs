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

fn compute_fee(is_vip: bool, amount: Decimal) -> Decimal {
    const D: i64 = 1_000_000;
    if is_vip {
        0
    } else if amount >= 10_000 * D {
        25 * D
    } else if amount >= 1_000 * D {
        10 * D
    } else {
        2 * D
    }
}

pub fn apply_tiered_debit(acc: Account, amount: Decimal) -> Result<Account, TransferErr> {
    const MAX_CAP: i64 = 1_000_000_000 * 1_000_000;
    if acc.frozen {
        Err(TransferErr::FrozenAccount)
    } else if amount <= 0 {
        Err(TransferErr::NonPositiveAmount)
    } else if amount > MAX_CAP {
        Err(TransferErr::DailyLimitExceeded)
    } else if acc.daily_used > acc.daily_limit || amount > acc.daily_limit - acc.daily_used {
        Err(TransferErr::DailyLimitExceeded)
    } else if amount > MAX_CAP - acc.daily_used {
        Err(TransferErr::BalanceCapExceeded)
    } else {
        let fee = compute_fee(acc.is_vip, amount);
        if amount + fee > acc.balance {
            Err(TransferErr::InsufficientFunds)
        } else {
            Ok(Account {
                balance: acc.balance - (amount + fee),
                daily_used: acc.daily_used + amount,
                ..acc
            })
        }
    }
}
