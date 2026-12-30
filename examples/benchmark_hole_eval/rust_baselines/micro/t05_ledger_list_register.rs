// Task T05: Bounded Ledger List Registration
//
// Specification:
// - Implement `register_account(accounts: Vec<Account>, new_id: i64, init_balance: Decimal, max_len: i64) -> Result<Vec<Account>, RegisterError>`.
// - `Decimal` is fixed-point micros (`i64`, scale 1_000_000; i.e. `1.0d == 1_000_000_i64`).
// - Preconditions:
//   * `(accounts.len() as i64) < 1_000_000`
//   * `0 <= max_len <= 1_000_000`
//   * Every existing `Account` in `accounts` has `id > 0` and `0 <= balance <= 1_000_000_000 * 1_000_000`.
//   * `new_id` and `init_balance` are unconstrained (`i64::MIN..=i64::MAX`).
// - Validation priority (strict order):
//   1. If `(accounts.len() as i64) >= max_len`, return `Err(RegisterError::CapacityFull)`.
//   2. Else if `new_id <= 0`, return `Err(RegisterError::InvalidId)`.
//   3. Else if `init_balance < 0` or `init_balance > 1_000_000_000 * 1_000_000` (1,000,000,000.0d),
//      return `Err(RegisterError::InvalidBalance)`.
//   4. Otherwise append `Account { id: new_id, balance: init_balance }` to the end of `accounts`,
//      preserving all prior elements at their original indices, and return `Ok(updated)`.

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
    let _ = (accounts, new_id, init_balance, max_len);
    todo!("implement register_account")
}
