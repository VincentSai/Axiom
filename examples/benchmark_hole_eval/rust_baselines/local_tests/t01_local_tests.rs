#[cfg(test)]
#[allow(unused_imports, dead_code)]
mod local_tests_t01 {
    use super::*;

    const ONE: Decimal = 1_000_000_i64;

    #[test]
    fn test_nominal_migration_splits_reserve() {
        let old = legacy_v1__Account {
            id: 1,
            balance: 1_000 * ONE,
        };
        let got = migrate_and_reserve(old, 250 * ONE);
        assert_eq!(
            got,
            Ok(core_v2__Account {
                id: 1,
                balance: 750 * ONE,
                reserve: 250 * ONE,
            })
        );
    }

    #[test]
    fn test_zero_reserve_migration() {
        let old = legacy_v1__Account {
            id: 42,
            balance: 500 * ONE,
        };
        let got = migrate_and_reserve(old, 0);
        assert_eq!(
            got,
            Ok(core_v2__Account {
                id: 42,
                balance: 500 * ONE,
                reserve: 0,
            })
        );
    }

    #[test]
    fn test_full_balance_as_reserve() {
        let old = legacy_v1__Account {
            id: 7,
            balance: 100 * ONE,
        };
        let got = migrate_and_reserve(old, 100 * ONE);
        assert_eq!(
            got,
            Ok(core_v2__Account {
                id: 7,
                balance: 0,
                reserve: 100 * ONE,
            })
        );
    }

    #[test]
    fn test_insufficient_balance_error() {
        let old = legacy_v1__Account {
            id: 3,
            balance: 50 * ONE,
        };
        assert_eq!(
            migrate_and_reserve(old, 100 * ONE),
            Err(common__MigrationError::InsufficientBalance)
        );
    }

    #[test]
    fn test_reserve_limit_exceeded_error() {
        let old = legacy_v1__Account {
            id: 9,
            balance: 200_000_000 * ONE,
        };
        assert_eq!(
            migrate_and_reserve(old, 150_000_000 * ONE),
            Err(common__MigrationError::ReserveLimitExceeded)
        );
    }

    #[test]
    fn test_zero_balance_zero_reserve() {
        let old = legacy_v1__Account { id: 10, balance: 0 };
        assert_eq!(
            migrate_and_reserve(old, 0),
            Ok(core_v2__Account {
                id: 10,
                balance: 0,
                reserve: 0,
            })
        );
    }
}
