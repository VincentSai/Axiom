//! Independent application check using a widened arithmetic oracle.
mod generated;

fn check(balance: i64, amount: i64, cap: i64) {
    let expected = (i128::from(balance) + i128::from(amount)).min(i128::from(cap));
    let received = generated::deposit(balance, amount, cap);
    assert_eq!(
        i128::from(received),
        expected,
        "{balance} + {amount} capped at {cap}"
    );
}

fn main() {
    let mut cases = 0;
    for cap in 0..=8 {
        for balance in 0..=cap {
            for amount in 0..=10 {
                check(balance, amount, cap);
                cases += 1;
            }
        }
    }
    let max = i64::MAX;
    for (balance, amount, cap) in [
        (max, 0, max),
        (max, 1, max),
        (max - 1, 1, max),
        (max - 1, max, max),
        (1, max, 2),
    ] {
        check(balance, amount, cap);
        cases += 1;
    }
    println!("{cases}");
}
