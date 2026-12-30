// Naive buggy Rust implementation for T03 (`safe_capped_credit`).
// Demonstrates the False-Positive Trap: passes typical developer local tests,
// but overflows `i64` (panicking in debug / wrapping in release) on `hidden_oracle`.

pub fn safe_capped_credit(balance: i64, deposit: i64, max_cap: i64) -> i64 {
    if balance + deposit >= max_cap {
        max_cap
    } else {
        balance + deposit
    }
}
