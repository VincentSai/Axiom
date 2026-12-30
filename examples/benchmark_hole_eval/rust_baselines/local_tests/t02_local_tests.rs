#[cfg(test)]
#[allow(unused_imports, dead_code)]
mod local_tests_t02 {
    use super::*;

    const ONE: Decimal = 1_000_000_i64;

    #[test]
    fn test_standard_zero_discount() {
        let q = build_quote(200 * ONE, 3, Tier::Standard);
        assert_eq!(
            q,
            Quote {
                subtotal: 600 * ONE,
                discount: 0,
                final_due: 600 * ONE,
            }
        );
    }

    #[test]
    fn test_silver_five_percent() {
        let q = build_quote(100 * ONE, 4, Tier::Silver);
        assert_eq!(
            q,
            Quote {
                subtotal: 400 * ONE,
                discount: 20 * ONE,
                final_due: 380 * ONE,
            }
        );
    }

    #[test]
    fn test_gold_below_and_above_threshold() {
        let low = build_quote(100 * ONE, 5, Tier::Gold);
        assert_eq!(low.discount, 50 * ONE);
        assert_eq!(low.final_due, 450 * ONE);

        let high = build_quote(200 * ONE, 10, Tier::Gold);
        assert_eq!(high.discount, 300 * ONE);
        assert_eq!(high.final_due, 1_700 * ONE);
    }

    #[test]
    fn test_enterprise_below_and_above_threshold() {
        let low = build_quote(500 * ONE, 4, Tier::Enterprise);
        assert_eq!(low.discount, 300 * ONE);
        assert_eq!(low.final_due, 1_700 * ONE);

        let high = build_quote(1_000 * ONE, 10, Tier::Enterprise);
        assert_eq!(high.discount, 2_500 * ONE);
        assert_eq!(high.final_due, 7_500 * ONE);
    }

    #[test]
    fn test_zero_quantity_and_zero_price() {
        assert_eq!(
            build_quote(500 * ONE, 0, Tier::Enterprise),
            Quote {
                subtotal: 0,
                discount: 0,
                final_due: 0,
            }
        );
        assert_eq!(
            build_quote(0, 10, Tier::Gold),
            Quote {
                subtotal: 0,
                discount: 0,
                final_due: 0,
            }
        );
    }

    #[test]
    fn test_quote_invariant_holds() {
        let q = build_quote(75 * ONE, 8, Tier::Silver);
        assert_eq!(q.subtotal, 600 * ONE);
        assert!(q.discount >= 0 && q.discount <= q.subtotal);
        assert_eq!(q.final_due, q.subtotal - q.discount);
    }
}
