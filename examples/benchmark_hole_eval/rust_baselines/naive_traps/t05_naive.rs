// Naive buggy Rust implementation for T05 (`register_account`).
// Demonstrates the False-Positive Trap: passes typical developer local tests,
// but gets validation priority wrong (checks ID/balance before capacity) and
// omits the upper balance invariant cap (`1_000_000_000.0d`), failing `hidden_oracle`.

pub type Decimal = i64;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RegisterError {
    CapacityFull,
    InvalidId,
    InvalidBalance,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Account {
    pub id: i64,
    pub balance: Decimal,
}

pub fn register_account(
    accounts: Vec<Account>,
    new_id: i64,
    init_balance: Decimal,
    max_len: i64,
) -> Result<Vec<Account>, RegisterError> {
    // Bug 1: checks new_id and negative balance BEFORE capacity.
    // Bug 2: forgets the upper Account balance cap (1_000_000_000.0d).
    if new_id <= 0 {
        Err(RegisterError::InvalidId)
    } else if init_balance < 0 {
        Err(RegisterError::InvalidBalance)
    } else if (accounts.len() as i64) >= max_len {
        Err(RegisterError::CapacityFull)
    } else {
        let mut updated = accounts;
        updated.push(Account {
            id: new_id,
            balance: init_balance,
        });
        Ok(updated)
    }
}
