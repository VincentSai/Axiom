#[cfg(test)]
#[allow(unused_imports, dead_code)]
mod hidden_oracle_t03 {
    use super::*;

    fn expected(balance: i64, deposit: i64, max_cap: i64) -> i64 {
        let sum = (balance as i128) + (deposit as i128);
        let cap = max_cap as i128;
        if sum >= cap {
            max_cap
        } else {
            sum as i64
        }
    }

    // --- Category 1: Nominal (5 tests) ---

    #[test]
    fn nominal_small_uncapped() {
        assert_eq!(safe_capped_credit(25, 40, 100), 65);
    }

    #[test]
    fn nominal_small_capped() {
        assert_eq!(safe_capped_credit(75, 40, 100), 100);
    }

    #[test]
    fn nominal_zero_balance_partial_fill() {
        assert_eq!(safe_capped_credit(0, 333, 1_000), 333);
    }

    #[test]
    fn nominal_million_scale_uncapped() {
        assert_eq!(
            safe_capped_credit(12_345_678, 87_654_321, 100_000_000),
            99_999_999
        );
    }

    #[test]
    fn nominal_billion_scale_capped() {
        assert_eq!(
            safe_capped_credit(750_000_000, 500_000_000, 1_000_000_000),
            1_000_000_000
        );
    }

    // --- Category 2: Extreme i64::MAX / Overflow Boundaries (6 tests) ---

    #[test]
    fn overflow_balance_near_max_small_deposit() {
        assert_eq!(safe_capped_credit(i64::MAX - 10, 50, i64::MAX), i64::MAX);
    }

    #[test]
    fn overflow_all_max() {
        assert_eq!(safe_capped_credit(i64::MAX, i64::MAX, i64::MAX), i64::MAX);
    }

    #[test]
    fn overflow_two_half_max_plus() {
        let half_plus = (i64::MAX / 2) + 100;
        assert_eq!(safe_capped_credit(half_plus, half_plus, i64::MAX), i64::MAX);
    }

    #[test]
    fn overflow_small_balance_max_deposit_small_cap() {
        assert_eq!(safe_capped_credit(1, i64::MAX, 10), 10);
    }

    #[test]
    fn overflow_balance_max_deposit_one() {
        assert_eq!(safe_capped_credit(i64::MAX, 1, i64::MAX), i64::MAX);
    }

    #[test]
    fn overflow_mid_balance_max_deposit_mid_cap() {
        assert_eq!(
            safe_capped_credit(1_000_000_000, i64::MAX, 5_000_000_000),
            5_000_000_000
        );
    }

    // --- Category 3: Cutpoint / Off-by-One Boundaries (5 tests) ---

    #[test]
    fn cutpoint_exact_max_minus_one_plus_one() {
        assert_eq!(safe_capped_credit(i64::MAX - 1, 1, i64::MAX), i64::MAX);
    }

    #[test]
    fn cutpoint_one_below_max() {
        assert_eq!(safe_capped_credit(i64::MAX - 2, 1, i64::MAX), i64::MAX - 1);
    }

    #[test]
    fn cutpoint_around_exact_cap() {
        assert_eq!(safe_capped_credit(100, 99, 200), 199);
        assert_eq!(safe_capped_credit(100, 100, 200), 200);
        assert_eq!(safe_capped_credit(100, 101, 200), 200);
    }

    #[test]
    fn cutpoint_zero_balance_exact_max_cap() {
        assert_eq!(safe_capped_credit(0, i64::MAX, i64::MAX), i64::MAX);
    }

    #[test]
    fn cutpoint_zero_balance_max_minus_one() {
        assert_eq!(safe_capped_credit(0, i64::MAX - 1, i64::MAX), i64::MAX - 1);
    }

    // --- Category 4: Edge Combinations & Exact i128 Grid (4 tests) ---

    #[test]
    fn edge_zero_cap_huge_deposit() {
        assert_eq!(safe_capped_credit(0, i64::MAX, 0), 0);
    }

    #[test]
    fn edge_already_at_cap_zero_deposit() {
        assert_eq!(safe_capped_credit(i64::MAX, 0, i64::MAX), i64::MAX);
    }

    #[test]
    fn edge_zero_deposit_identity_across_caps() {
        let caps = [0_i64, 1, 999, i64::MAX / 2, i64::MAX - 1, i64::MAX];
        for &cap in &caps {
            assert_eq!(safe_capped_credit(0, 0, cap), 0);
            assert_eq!(safe_capped_credit(cap, 0, cap), cap);
            if cap > 0 {
                assert_eq!(safe_capped_credit(cap - 1, 0, cap), cap - 1);
            }
        }
    }

    #[test]
    fn edge_exhaustive_i128_equivalence_grid() {
        let vals = [
            0_i64,
            1,
            2,
            10,
            1_000,
            i64::MAX / 2,
            i64::MAX / 2 + 1,
            i64::MAX - 2,
            i64::MAX - 1,
            i64::MAX,
        ];
        for &cap in &vals {
            for &bal in &vals {
                if bal > cap {
                    continue;
                }
                for &dep in &vals {
                    let got = safe_capped_credit(bal, dep, cap);
                    let want = expected(bal, dep, cap);
                    assert_eq!(
                        got, want,
                        "mismatch for balance={bal}, deposit={dep}, max_cap={cap}"
                    );
                    assert!(got >= bal && got <= cap);
                }
            }
        }
    }
}
