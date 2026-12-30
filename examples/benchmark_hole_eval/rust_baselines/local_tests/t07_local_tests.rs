#[cfg(test)]
#[allow(unused_imports, dead_code)]
mod local_tests_t07 {
    use super::*;

    const ONE: Decimal = 1_000_000_i64;

    #[test]
    fn test_nominal_reservation_succeeds() {
        let p = Portfolio {
            id: 1,
            available: 1_000 * ONE,
            locked_margin: 0,
        };
        assert_eq!(
            reserve_margin(p, 300 * ONE, 20),
            Some(Portfolio {
                id: 1,
                available: 700 * ONE,
                locked_margin: 300 * ONE,
            })
        );
    }

    #[test]
    fn test_zero_margin_rejected() {
        let p = Portfolio {
            id: 2,
            available: 1_000 * ONE,
            locked_margin: 0,
        };
        assert_eq!(reserve_margin(p, 0, 10), None);
    }

    #[test]
    fn test_high_risk_score_rejected() {
        let p = Portfolio {
            id: 3,
            available: 1_000 * ONE,
            locked_margin: 0,
        };
        assert_eq!(reserve_margin(p, 100 * ONE, 90), None);
    }

    #[test]
    fn test_exceeds_half_capital_rejected() {
        let p = Portfolio {
            id: 4,
            available: 800 * ONE,
            locked_margin: 200 * ONE,
        };
        assert_eq!(reserve_margin(p, 400 * ONE, 25), None);
    }

    #[test]
    fn test_incremental_reservation_conserves_capital() {
        let p = Portfolio {
            id: 5,
            available: 800 * ONE,
            locked_margin: 200 * ONE,
        };
        let next = reserve_margin(p, 200 * ONE, 50).expect("expected Some");
        assert_eq!(next.id, 5);
        assert_eq!(next.available + next.locked_margin, p.available + p.locked_margin);
    }
}
