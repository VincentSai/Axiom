#[cfg(test)]
#[allow(unused_imports, dead_code)]
mod local_tests_t05 {
    use super::*;

    const ONE: Decimal = 1_000_000_i64;

    #[test]
    fn test_append_to_empty_list() {
        let got = register_account(vec![], 1, 100 * ONE, 5);
        assert_eq!(
            got,
            Ok(vec![Account {
                id: 1,
                balance: 100 * ONE,
            }])
        );
    }

    #[test]
    fn test_append_preserves_existing_accounts() {
        let existing = vec![Account {
            id: 1,
            balance: 50 * ONE,
        }];
        let got = register_account(existing, 2, 200 * ONE, 5);
        assert_eq!(
            got,
            Ok(vec![
                Account {
                    id: 1,
                    balance: 50 * ONE,
                },
                Account {
                    id: 2,
                    balance: 200 * ONE,
                },
            ])
        );
    }

    #[test]
    fn test_reject_capacity_full() {
        let existing = vec![
            Account {
                id: 1,
                balance: 50 * ONE,
            },
            Account {
                id: 2,
                balance: 60 * ONE,
            },
        ];
        assert_eq!(
            register_account(existing, 3, 100 * ONE, 2),
            Err(RegisterError::CapacityFull)
        );
    }

    #[test]
    fn test_reject_invalid_id() {
        assert_eq!(
            register_account(vec![], 0, 100 * ONE, 5),
            Err(RegisterError::InvalidId)
        );
        assert_eq!(
            register_account(vec![], -5, 100 * ONE, 5),
            Err(RegisterError::InvalidId)
        );
    }

    #[test]
    fn test_reject_negative_balance() {
        assert_eq!(
            register_account(vec![], 1, -10 * ONE, 5),
            Err(RegisterError::InvalidBalance)
        );
    }

    #[test]
    fn test_zero_initial_balance_allowed() {
        assert_eq!(
            register_account(vec![], 10, 0, 3),
            Ok(vec![Account { id: 10, balance: 0 }])
        );
    }
}
