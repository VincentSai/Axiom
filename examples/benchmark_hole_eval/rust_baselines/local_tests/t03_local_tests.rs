#[cfg(test)]
#[allow(unused_imports, dead_code)]
mod local_tests_t03 {
    use super::*;

    #[test]
    fn test_nominal_below_cap() {
        assert_eq!(safe_capped_credit(100, 50, 200), 150);
    }

    #[test]
    fn test_nominal_exceeds_cap() {
        assert_eq!(safe_capped_credit(100, 150, 200), 200);
    }

    #[test]
    fn test_exact_cap_match() {
        assert_eq!(safe_capped_credit(120, 80, 200), 200);
    }

    #[test]
    fn test_zero_deposit_preserves_balance() {
        assert_eq!(safe_capped_credit(500, 0, 1_000), 500);
    }

    #[test]
    fn test_all_zero_inputs() {
        assert_eq!(safe_capped_credit(0, 0, 0), 0);
    }

    #[test]
    fn test_already_at_cap_and_typical_large_amounts() {
        assert_eq!(safe_capped_credit(1_000_000, 250_000, 1_000_000), 1_000_000);
        assert_eq!(
            safe_capped_credit(0, 500_000_000, 1_000_000_000),
            500_000_000
        );
    }
}
