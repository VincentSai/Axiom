// Task T01 (Group 2: Rust Micro-Worker): Namespaced Settlement Migration
//
// Specification:
// - Implement `migrate_and_reserve(old: legacy_v1__Account, reserve_add: Decimal) -> Result<core_v2__Account, common__MigrationError>`.
// - `Decimal` is fixed-point micros (`i64`, scale 1_000_000; i.e. `1.0d == 1_000_000_i64`).
// - Preconditions:
//   * `old.id > 0`
//   * `0 <= old.balance <= 1_000_000_000 * 1_000_000` (1,000,000,000.0d)
//   * `0 <= reserve_add <= 1_000_000_000 * 1_000_000` (1,000,000,000.0d)
// - Validation priority (strict order):
//   1. If `old.balance < reserve_add`, return `Err(common__MigrationError::InsufficientBalance)`.
//   2. Else if `reserve_add > 100_000_000 * 1_000_000` (100,000,000.0d), return `Err(common__MigrationError::ReserveLimitExceeded)`.
//   3. Otherwise return `Ok(core_v2__Account { id: old.id, balance: old.balance - reserve_add, reserve: reserve_add })`,
//      preserving `id` and conserving total equity (`acc.balance + acc.reserve == old.balance`).

pub type Decimal = i64;

#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(non_camel_case_types)]
pub enum common__MigrationError {
    InsufficientBalance,
    ReserveLimitExceeded,
}

#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(non_camel_case_types)]
pub struct legacy_v1__Account {
    pub id: i64,
    pub balance: Decimal,
}

#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(non_camel_case_types)]
pub struct core_v2__Account {
    pub id: i64,
    pub balance: Decimal,
    pub reserve: Decimal,
}

pub fn migrate_and_reserve(
    old: legacy_v1__Account,
    reserve_add: Decimal,
) -> Result<core_v2__Account, common__MigrationError> {
    let _ = (old, reserve_add);
    todo!("implement migrate_and_reserve")
}
