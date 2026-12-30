#[cfg(test)]
#[allow(unused_imports, dead_code)]
mod hidden_oracle_t05 {
    use super::*;

    const ONE: Decimal = 1_000_000_i64;
    const MAX_BAL: Decimal = 1_000_000_000 * ONE;

    // --- Category 1: Nominal (5 tests) ---

    #[test]
    fn nominal_register_first_account() {
        assert_eq!(
            register_account(vec![], 101, 250 * ONE, 10),
            Ok(vec![Account {
                id: 101,
                balance: 250 * ONE,
            }])
        );
    }

    #[test]
    fn nominal_register_preserves_multi_element_prefix() {
        let initial = vec![
            Account {
                id: 1,
                balance: 10 * ONE,
            },
            Account {
                id: 2,
                balance: 20 * ONE,
            },
            Account {
                id: 3,
                balance: 30 * ONE,
            },
        ];
        let res = register_account(initial.clone(), 4, 40 * ONE, 10).expect("expected Ok");
        assert_eq!(res.len(), 4);
        assert_eq!(&res[..3], &initial[..]);
        assert_eq!(
            res[3],
            Account {
                id: 4,
                balance: 40 * ONE,
            }
        );
    }

    #[test]
    fn nominal_zero_balance_account() {
        assert_eq!(
            register_account(vec![], 7, 0, 1),
            Ok(vec![Account { id: 7, balance: 0 }])
        );
    }

    #[test]
    fn nominal_fractional_micro_balance() {
        assert_eq!(
            register_account(vec![], 8, 987_654_321, 5),
            Ok(vec![Account {
                id: 8,
                balance: 987_654_321,
            }])
        );
    }

    #[test]
    fn nominal_exact_max_balance_allowed() {
        assert_eq!(
            register_account(vec![], 9, MAX_BAL, 2),
            Ok(vec![Account {
                id: 9,
                balance: MAX_BAL,
            }])
        );
    }

    // --- Category 2: Extreme i64::MAX / i64::MIN Boundaries (6 tests) ---

    #[test]
    fn extreme_i64_max_id_accepted() {
        assert_eq!(
            register_account(vec![], i64::MAX, ONE, 1),
            Ok(vec![Account {
                id: i64::MAX,
                balance: ONE,
            }])
        );
    }

    #[test]
    fn extreme_i64_min_id_rejected() {
        assert_eq!(
            register_account(vec![], i64::MIN, ONE, 5),
            Err(RegisterError::InvalidId)
        );
    }

    #[test]
    fn extreme_i64_max_balance_rejected() {
        assert_eq!(
            register_account(vec![], 1, i64::MAX, 5),
            Err(RegisterError::InvalidBalance)
        );
    }

    #[test]
    fn extreme_i64_min_balance_rejected() {
        assert_eq!(
            register_account(vec![], 1, i64::MIN, 5),
            Err(RegisterError::InvalidBalance)
        );
    }

    #[test]
    fn extreme_max_len_zero_rejects_empty_list() {
        assert_eq!(
            register_account(vec![], 1, ONE, 0),
            Err(RegisterError::CapacityFull)
        );
    }

    #[test]
    fn extreme_max_len_one_million_accepts() {
        let got = register_account(vec![], 42, MAX_BAL, 1_000_000).expect("expected Ok");
        assert_eq!(got.len(), 1);
        assert_eq!(got[0], Account { id: 42, balance: MAX_BAL });
    }

    // --- Category 3: Cutpoint / Off-by-One Boundaries (5 tests) ---

    #[test]
    fn cutpoint_len_vs_max_len_boundary() {
        let one_elem = vec![Account { id: 1, balance: 0 }];
        assert!(register_account(one_elem.clone(), 2, 0, 2).is_ok());
        assert_eq!(
            register_account(one_elem.clone(), 2, 0, 1),
            Err(RegisterError::CapacityFull)
        );
        // Existing list strictly exceeds max_len (e.g. tightened cap).
        let two_elems = vec![
            Account { id: 1, balance: 0 },
            Account { id: 2, balance: 0 },
        ];
        assert_eq!(
            register_account(two_elems, 3, 0, 1),
            Err(RegisterError::CapacityFull)
        );
    }

    #[test]
    fn cutpoint_id_zero_vs_one() {
        assert_eq!(
            register_account(vec![], 0, 0, 5),
            Err(RegisterError::InvalidId)
        );
        assert_eq!(
            register_account(vec![], 1, 0, 5),
            Ok(vec![Account { id: 1, balance: 0 }])
        );
    }

    #[test]
    fn cutpoint_balance_minus_one_micro_vs_zero() {
        assert_eq!(
            register_account(vec![], 1, -1, 5),
            Err(RegisterError::InvalidBalance)
        );
        assert_eq!(
            register_account(vec![], 1, 0, 5),
            Ok(vec![Account { id: 1, balance: 0 }])
        );
    }

    #[test]
    fn cutpoint_balance_max_vs_max_plus_one_micro() {
        assert_eq!(
            register_account(vec![], 1, MAX_BAL, 5),
            Ok(vec![Account {
                id: 1,
                balance: MAX_BAL,
            }])
        );
        assert_eq!(
            register_account(vec![], 1, MAX_BAL + 1, 5),
            Err(RegisterError::InvalidBalance)
        );
    }

    #[test]
    fn cutpoint_len_exceeds_zero_max_len() {
        let existing = vec![Account {
            id: 5,
            balance: 100 * ONE,
        }];
        assert_eq!(
            register_account(existing, 6, 100 * ONE, 0),
            Err(RegisterError::CapacityFull)
        );
    }

    // --- Category 4: Multi-Error Priority & Sequential Invariants (4 tests) ---

    #[test]
    fn priority_capacity_full_beats_invalid_id() {
        let full = vec![Account { id: 1, balance: 0 }];
        assert_eq!(
            register_account(full, 0, 100 * ONE, 1),
            Err(RegisterError::CapacityFull)
        );
        assert_eq!(
            register_account(vec![], -99, 100 * ONE, 0),
            Err(RegisterError::CapacityFull)
        );
    }

    #[test]
    fn priority_capacity_full_beats_invalid_balance() {
        let full = vec![Account { id: 1, balance: 0 }];
        assert_eq!(
            register_account(full.clone(), 2, -1, 1),
            Err(RegisterError::CapacityFull)
        );
        assert_eq!(
            register_account(full, 2, MAX_BAL + 1, 1),
            Err(RegisterError::CapacityFull)
        );
    }

    #[test]
    fn priority_invalid_id_beats_invalid_balance() {
        assert_eq!(
            register_account(vec![], 0, -500, 5),
            Err(RegisterError::InvalidId)
        );
        assert_eq!(
            register_account(vec![], -1, MAX_BAL + 1, 5),
            Err(RegisterError::InvalidId)
        );
        assert_eq!(
            register_account(vec![], i64::MIN, i64::MAX, 5),
            Err(RegisterError::InvalidId)
        );
    }

    #[test]
    fn priority_all_three_errors_and_sequential_prefix_preservation() {
        // All 3 errors triggered simultaneously: CapacityFull MUST win.
        assert_eq!(
            register_account(vec![], 0, i64::MIN, 0),
            Err(RegisterError::CapacityFull)
        );
        assert_eq!(
            register_account(vec![], -1, i64::MAX, 0),
            Err(RegisterError::CapacityFull)
        );

        // Sequential 25-account registration verifying strict prefix preservation.
        let mut ledger: Vec<Account> = Vec::new();
        for i in 1..=25_i64 {
            let prev = ledger.clone();
            let bal = i * ONE;
            ledger = register_account(ledger, i, bal, 25).expect("expected Ok");
            assert_eq!(ledger.len(), i as usize);
            assert_eq!(&ledger[..(i - 1) as usize], &prev[..]);
            assert_eq!(ledger[(i - 1) as usize], Account { id: i, balance: bal });
        }
        assert_eq!(
            register_account(ledger, 26, ONE, 25),
            Err(RegisterError::CapacityFull)
        );
    }
}
