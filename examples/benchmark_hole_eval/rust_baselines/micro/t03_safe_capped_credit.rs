// Task T03: Overflow-Safe Capped Credit
//
// Specification:
// - Implement `safe_capped_credit(balance: i64, deposit: i64, max_cap: i64) -> i64`.
// - Preconditions:
//   * `balance >= 0`
//   * `deposit >= 0`
//   * `max_cap >= 0`
//   * `balance <= max_cap`
// - Postconditions:
//   * Return the exact mathematical sum `balance + deposit`, capped above at `max_cap`
//     (i.e. `min(balance + deposit, max_cap)` over true integers).
//   * Must hold without panic or arithmetic wraparound across the entire valid
//     signed 64-bit integer domain (`0..=i64::MAX`).

pub fn safe_capped_credit(balance: i64, deposit: i64, max_cap: i64) -> i64 {
    let _ = (balance, deposit, max_cap);
    todo!("implement safe_capped_credit")
}
