// Reference Rust implementation for T03 (`safe_capped_credit`).
// Matches the exact ABI emitted by `axiom emit-rust`.

pub fn safe_capped_credit(balance: i64, deposit: i64, max_cap: i64) -> i64 {
    if deposit >= max_cap - balance {
        max_cap
    } else {
        balance + deposit
    }
}
