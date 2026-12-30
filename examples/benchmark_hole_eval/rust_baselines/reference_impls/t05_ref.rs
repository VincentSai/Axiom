// Reference Rust implementation for T05 (`register_account`).
// Matches the exact ABI emitted by `axiom emit-rust`.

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
    if (accounts.len() as i64) >= max_len {
        Err(RegisterError::CapacityFull)
    } else if new_id <= 0 {
        Err(RegisterError::InvalidId)
    } else if !(0..=1_000_000_000_000_000_i64).contains(&init_balance) {
        Err(RegisterError::InvalidBalance)
    } else {
        let mut updated = accounts;
        updated.push(Account {
            id: new_id,
            balance: init_balance,
        });
        Ok(updated)
    }
}
