// Reference Rust implementation for T01 (`migrate_and_reserve`).
// Matches the exact ABI emitted by `axiom emit-rust`.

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
    if old.balance < reserve_add {
        Err(common__MigrationError::InsufficientBalance)
    } else if reserve_add > 100_000_000_000_000_i64 {
        Err(common__MigrationError::ReserveLimitExceeded)
    } else {
        Ok(core_v2__Account {
            id: old.id,
            balance: old.balance - reserve_add,
            reserve: reserve_add,
        })
    }
}
