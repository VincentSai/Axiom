#[cfg(test)]
#[allow(unused_imports, dead_code)]
mod hidden_oracle_t01 {
    use super::*;

    const ONE: Decimal = 1_000_000_i64;
    const RESERVE_CAP: Decimal = 100_000_000 * ONE;
    const MAX_BALANCE: Decimal = 1_000_000_000 * ONE;

    // --- Category 1: Nominal (5 tests) ---

    #[test]
    fn nominal_standard_reserve_split() {
        let old = legacy_v1__Account {
            id: 101,
            balance: 50_000 * ONE,
        };
        assert_eq!(
            migrate_and_reserve(old, 12_500 * ONE),
            Ok(core_v2__Account {
                id: 101,
                balance: 37_500 * ONE,
                reserve: 12_500 * ONE,
            })
        );
    }

    #[test]
    fn nominal_fractional_micros_exact() {
        let old = legacy_v1__Account {
            id: 202,
            balance: 123_456_789,
        };
        let add = 45_678_901;
        assert_eq!(
            migrate_and_reserve(old, add),
            Ok(core_v2__Account {
                id: 202,
                balance: 77_777_888,
                reserve: 45_678_901,
            })
        );
    }

    #[test]
    fn nominal_zero_reserve_preserves_full_balance() {
        let old = legacy_v1__Account {
            id: 303,
            balance: 9_876_543 * ONE,
        };
        assert_eq!(
            migrate_and_reserve(old, 0),
            Ok(core_v2__Account {
                id: 303,
                balance: 9_876_543 * ONE,
                reserve: 0,
            })
        );
    }

    #[test]
    fn nominal_full_sweep_below_cap() {
        let old = legacy_v1__Account {
            id: 404,
            balance: 50_000_000 * ONE,
        };
        assert_eq!(
            migrate_and_reserve(old, 50_000_000 * ONE),
            Ok(core_v2__Account {
                id: 404,
                balance: 0,
                reserve: 50_000_000 * ONE,
            })
        );
    }

    #[test]
    fn nominal_single_micro_unit() {
        let old = legacy_v1__Account { id: 505, balance: 1 };
        assert_eq!(
            migrate_and_reserve(old, 1),
            Ok(core_v2__Account {
                id: 505,
                balance: 0,
                reserve: 1,
            })
        );
    }

    // --- Category 2: Extreme Upper / i64::MAX Boundaries (6 tests) ---

    #[test]
    fn extreme_max_balance_at_exact_reserve_cap() {
        let old = legacy_v1__Account {
            id: 1,
            balance: MAX_BALANCE,
        };
        assert_eq!(
            migrate_and_reserve(old, RESERVE_CAP),
            Ok(core_v2__Account {
                id: 1,
                balance: MAX_BALANCE - RESERVE_CAP,
                reserve: RESERVE_CAP,
            })
        );
    }

    #[test]
    fn extreme_max_balance_zero_reserve() {
        let old = legacy_v1__Account {
            id: 2,
            balance: MAX_BALANCE,
        };
        assert_eq!(
            migrate_and_reserve(old, 0),
            Ok(core_v2__Account {
                id: 2,
                balance: MAX_BALANCE,
                reserve: 0,
            })
        );
    }

    #[test]
    fn extreme_max_balance_max_reserve_rejected_limit() {
        let old = legacy_v1__Account {
            id: 3,
            balance: MAX_BALANCE,
        };
        assert_eq!(
            migrate_and_reserve(old, MAX_BALANCE),
            Err(common__MigrationError::ReserveLimitExceeded)
        );
    }

    #[test]
    fn extreme_i64_max_account_id_preserved() {
        let old = legacy_v1__Account {
            id: i64::MAX,
            balance: 10 * ONE,
        };
        assert_eq!(
            migrate_and_reserve(old, 4 * ONE),
            Ok(core_v2__Account {
                id: i64::MAX,
                balance: 6 * ONE,
                reserve: 4 * ONE,
            })
        );
    }

    #[test]
    fn extreme_min_positive_id_preserved() {
        let old = legacy_v1__Account { id: 1, balance: 0 };
        assert_eq!(
            migrate_and_reserve(old, 0),
            Ok(core_v2__Account {
                id: 1,
                balance: 0,
                reserve: 0,
            })
        );
    }

    #[test]
    fn extreme_max_balance_one_micro_reserve() {
        let old = legacy_v1__Account {
            id: 999_999,
            balance: MAX_BALANCE,
        };
        assert_eq!(
            migrate_and_reserve(old, 1),
            Ok(core_v2__Account {
                id: 999_999,
                balance: MAX_BALANCE - 1,
                reserve: 1,
            })
        );
    }

    // --- Category 3: Cutpoint / Off-by-One Boundaries (5 tests) ---

    #[test]
    fn cutpoint_exact_reserve_cap_inclusive_full_sweep() {
        let old = legacy_v1__Account {
            id: 11,
            balance: RESERVE_CAP,
        };
        assert_eq!(
            migrate_and_reserve(old, RESERVE_CAP),
            Ok(core_v2__Account {
                id: 11,
                balance: 0,
                reserve: RESERVE_CAP,
            })
        );
    }

    #[test]
    fn cutpoint_reserve_cap_plus_one_micro_rejected() {
        let old = legacy_v1__Account {
            id: 12,
            balance: MAX_BALANCE,
        };
        assert_eq!(
            migrate_and_reserve(old, RESERVE_CAP + 1),
            Err(common__MigrationError::ReserveLimitExceeded)
        );
    }

    #[test]
    fn cutpoint_reserve_cap_minus_one_micro_accepted() {
        let old = legacy_v1__Account {
            id: 13,
            balance: RESERVE_CAP,
        };
        assert_eq!(
            migrate_and_reserve(old, RESERVE_CAP - 1),
            Ok(core_v2__Account {
                id: 13,
                balance: 1,
                reserve: RESERVE_CAP - 1,
            })
        );
    }

    #[test]
    fn cutpoint_balance_one_micro_short_of_reserve() {
        let old = legacy_v1__Account {
            id: 14,
            balance: RESERVE_CAP - 1,
        };
        assert_eq!(
            migrate_and_reserve(old, RESERVE_CAP),
            Err(common__MigrationError::InsufficientBalance)
        );
    }

    #[test]
    fn cutpoint_zero_balance_one_micro_reserve_insufficient() {
        let old = legacy_v1__Account { id: 15, balance: 0 };
        assert_eq!(
            migrate_and_reserve(old, 1),
            Err(common__MigrationError::InsufficientBalance)
        );
    }

    // --- Category 4: Multi-Error Priority & Conservation Grid (4 tests) ---

    #[test]
    fn priority_insufficient_beats_reserve_limit_exceeded() {
        // Both `old.balance < reserve_add` AND `reserve_add > RESERVE_CAP` hold.
        // Validation priority MUST return `InsufficientBalance`.
        let old = legacy_v1__Account {
            id: 21,
            balance: 50_000_000 * ONE,
        };
        assert_eq!(
            migrate_and_reserve(old, 150_000_000 * ONE),
            Err(common__MigrationError::InsufficientBalance)
        );
    }

    #[test]
    fn priority_exact_cap_balance_vs_cap_plus_one_reserve() {
        // `old.balance == RESERVE_CAP`, `reserve_add == RESERVE_CAP + 1`.
        // Both failure conditions hold simultaneously; InsufficientBalance wins.
        let old = legacy_v1__Account {
            id: 22,
            balance: RESERVE_CAP,
        };
        assert_eq!(
            migrate_and_reserve(old, RESERVE_CAP + 1),
            Err(common__MigrationError::InsufficientBalance)
        );
    }

    #[test]
    fn priority_zero_balance_max_reserve_insufficient() {
        let old = legacy_v1__Account { id: 23, balance: 0 };
        assert_eq!(
            migrate_and_reserve(old, MAX_BALANCE),
            Err(common__MigrationError::InsufficientBalance)
        );
    }

    #[test]
    fn invariant_equity_conservation_grid() {
        let balances = [
            0,
            1,
            ONE,
            RESERVE_CAP - 1,
            RESERVE_CAP,
            RESERVE_CAP + 1,
            MAX_BALANCE,
        ];
        let reserves = [
            0,
            1,
            ONE,
            RESERVE_CAP - 1,
            RESERVE_CAP,
            RESERVE_CAP + 1,
            MAX_BALANCE,
        ];
        for (idx, &bal) in balances.iter().enumerate() {
            for &res in &reserves {
                let old = legacy_v1__Account {
                    id: (idx as i64) + 1,
                    balance: bal,
                };
                let got = migrate_and_reserve(old, res);
                if bal < res {
                    assert_eq!(got, Err(common__MigrationError::InsufficientBalance));
                } else if res > RESERVE_CAP {
                    assert_eq!(got, Err(common__MigrationError::ReserveLimitExceeded));
                } else {
                    let acc = got.expect("expected Ok migration");
                    assert_eq!(acc.id, old.id);
                    assert_eq!(acc.reserve, res);
                    assert_eq!(acc.balance + acc.reserve, old.balance);
                    assert!(acc.balance >= 0 && acc.reserve >= 0 && acc.reserve <= RESERVE_CAP);
                }
            }
        }
    }
}
