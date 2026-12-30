#[cfg(test)]
#[allow(unused_imports, dead_code)]
mod local_tests_t04 {
    use super::*;

    #[test]
    fn test_retail_round_amount() {
        assert_eq!(tiered_fee_cents(10_000, FeeTier::Retail), 251);
    }

    #[test]
    fn test_institutional_round_amount() {
        assert_eq!(tiered_fee_cents(10_000, FeeTier::Institutional), 53);
    }

    #[test]
    fn test_zero_fee_tier() {
        assert_eq!(tiered_fee_cents(1_000_000, FeeTier::ZeroFee), 0);
    }

    #[test]
    fn test_zero_amount_all_tiers() {
        assert_eq!(tiered_fee_cents(0, FeeTier::Retail), 0);
        assert_eq!(tiered_fee_cents(0, FeeTier::Institutional), 0);
        assert_eq!(tiered_fee_cents(0, FeeTier::ZeroFee), 0);
    }

    #[test]
    fn test_small_floor_rounding() {
        assert_eq!(tiered_fee_cents(50, FeeTier::Retail), 1);
        assert_eq!(tiered_fee_cents(100, FeeTier::Institutional), 0);
    }

    #[test]
    fn test_realistic_large_trade() {
        assert_eq!(tiered_fee_cents(500_000_000, FeeTier::Retail), 12_550_000);
        assert_eq!(
            tiered_fee_cents(500_000_000, FeeTier::Institutional),
            2_650_000
        );
    }
}
