#[cfg(test)]
#[allow(unused_imports, dead_code)]
mod hidden_oracle_t04 {
    use super::*;

    fn expected(amount_cents: i64, tier: FeeTier) -> i64 {
        let bps: i128 = match tier {
            FeeTier::Retail => 251,
            FeeTier::Institutional => 53,
            FeeTier::ZeroFee => 0,
        };
        (((amount_cents as i128) * bps) / 10_000) as i64
    }

    // --- Category 1: Nominal (5 tests) ---

    #[test]
    fn nominal_retail_standard() {
        assert_eq!(tiered_fee_cents(100_000, FeeTier::Retail), 2_510);
        assert_eq!(tiered_fee_cents(123_456, FeeTier::Retail), 3_098);
    }

    #[test]
    fn nominal_institutional_standard() {
        assert_eq!(tiered_fee_cents(100_000, FeeTier::Institutional), 530);
        assert_eq!(tiered_fee_cents(123_456, FeeTier::Institutional), 654);
    }

    #[test]
    fn nominal_zero_fee_various() {
        assert_eq!(tiered_fee_cents(0, FeeTier::ZeroFee), 0);
        assert_eq!(tiered_fee_cents(42, FeeTier::ZeroFee), 0);
        assert_eq!(tiered_fee_cents(999_999_999, FeeTier::ZeroFee), 0);
    }

    #[test]
    fn nominal_small_nonzero_amounts() {
        assert_eq!(tiered_fee_cents(1, FeeTier::Retail), 0);
        assert_eq!(tiered_fee_cents(100, FeeTier::Retail), 2);
        assert_eq!(tiered_fee_cents(1_000, FeeTier::Institutional), 5);
    }

    #[test]
    fn nominal_multi_million_cents() {
        assert_eq!(
            tiered_fee_cents(9_876_543_210, FeeTier::Retail),
            247_901_234
        );
        assert_eq!(
            tiered_fee_cents(9_876_543_210, FeeTier::Institutional),
            52_345_679
        );
    }

    // --- Category 2: Extreme i64::MAX / Overflow Boundaries (6 tests) ---

    #[test]
    fn overflow_retail_i64_max() {
        assert_eq!(
            tiered_fee_cents(i64::MAX, FeeTier::Retail),
            231_506_638_125_054_872
        );
    }

    #[test]
    fn overflow_institutional_i64_max() {
        assert_eq!(
            tiered_fee_cents(i64::MAX, FeeTier::Institutional),
            48_883_871_795_330_311
        );
    }

    #[test]
    fn overflow_retail_just_above_mul_limit() {
        let amt = (i64::MAX / 251) + 1;
        assert_eq!(
            tiered_fee_cents(amt, FeeTier::Retail),
            expected(amt, FeeTier::Retail)
        );
    }

    #[test]
    fn overflow_institutional_just_above_mul_limit() {
        let amt = (i64::MAX / 53) + 1;
        assert_eq!(
            tiered_fee_cents(amt, FeeTier::Institutional),
            expected(amt, FeeTier::Institutional)
        );
    }

    #[test]
    fn overflow_zero_fee_i64_max() {
        assert_eq!(tiered_fee_cents(i64::MAX, FeeTier::ZeroFee), 0);
    }

    #[test]
    fn overflow_high_bit_amounts_all_tiers() {
        let amounts = [
            1_000_000_000_000_000_000_i64,
            i64::MAX / 2,
            i64::MAX - 9_999,
            i64::MAX - 1,
            i64::MAX,
        ];
        for &amt in &amounts {
            for tier in [FeeTier::Retail, FeeTier::Institutional, FeeTier::ZeroFee] {
                assert_eq!(
                    tiered_fee_cents(amt, tier),
                    expected(amt, tier),
                    "mismatch for amt={amt}, tier={tier:?}"
                );
            }
        }
    }

    // --- Category 3: Cutpoint / Off-by-One Rounding Boundaries (5 tests) ---

    #[test]
    fn cutpoint_retail_first_cent_threshold() {
        // 39 * 251 = 9_789 -> 0; 40 * 251 = 10_040 -> 1
        assert_eq!(tiered_fee_cents(39, FeeTier::Retail), 0);
        assert_eq!(tiered_fee_cents(40, FeeTier::Retail), 1);
    }

    #[test]
    fn cutpoint_institutional_first_cent_threshold() {
        // 188 * 53 = 9_964 -> 0; 189 * 53 = 10_017 -> 1
        assert_eq!(tiered_fee_cents(188, FeeTier::Institutional), 0);
        assert_eq!(tiered_fee_cents(189, FeeTier::Institutional), 1);
    }

    #[test]
    fn cutpoint_exact_10000_neighbors() {
        assert_eq!(tiered_fee_cents(9_999, FeeTier::Retail), 250);
        assert_eq!(tiered_fee_cents(10_000, FeeTier::Retail), 251);
        assert_eq!(tiered_fee_cents(10_001, FeeTier::Retail), 251);
        assert_eq!(tiered_fee_cents(9_999, FeeTier::Institutional), 52);
        assert_eq!(tiered_fee_cents(10_000, FeeTier::Institutional), 53);
        assert_eq!(tiered_fee_cents(10_001, FeeTier::Institutional), 53);
    }

    #[test]
    fn cutpoint_just_below_retail_mul_limit() {
        let amt = i64::MAX / 251;
        assert_eq!(
            tiered_fee_cents(amt, FeeTier::Retail),
            expected(amt, FeeTier::Retail)
        );
    }

    #[test]
    fn cutpoint_f64_precision_loss_trap() {
        // Above 2^53 where IEEE-754 f64 loses low-bit integer precision.
        let base = 1_i64 << 53;
        for delta in [0_i64, 1, 39, 40, 188, 189, 9_999] {
            let amt = base + delta;
            assert_eq!(
                tiered_fee_cents(amt, FeeTier::Retail),
                expected(amt, FeeTier::Retail)
            );
            assert_eq!(
                tiered_fee_cents(amt, FeeTier::Institutional),
                expected(amt, FeeTier::Institutional)
            );
        }
    }

    // --- Category 4: Edge Invariants & Exhaustive Sweep (4 tests) ---

    #[test]
    fn edge_tier_ordering_across_scale() {
        let amounts = [0_i64, 1, 40, 189, 10_000, 1_000_000_000, i64::MAX];
        for &amt in &amounts {
            let z = tiered_fee_cents(amt, FeeTier::ZeroFee);
            let inst = tiered_fee_cents(amt, FeeTier::Institutional);
            let ret = tiered_fee_cents(amt, FeeTier::Retail);
            assert_eq!(z, 0);
            assert!(z <= inst && inst <= ret && ret <= amt);
        }
    }

    #[test]
    fn edge_monotonicity_near_max() {
        let lo = tiered_fee_cents(i64::MAX - 40, FeeTier::Retail);
        let hi = tiered_fee_cents(i64::MAX, FeeTier::Retail);
        assert_eq!(hi - lo, 1);
    }

    #[test]
    fn edge_remainder_carry_boundary() {
        let base = 10_000_000_000_000_000_i64;
        assert_eq!(
            tiered_fee_cents(base + 39, FeeTier::Retail),
            expected(base + 39, FeeTier::Retail)
        );
        assert_eq!(
            tiered_fee_cents(base + 40, FeeTier::Retail),
            expected(base + 40, FeeTier::Retail)
        );
        assert_eq!(
            tiered_fee_cents(base + 9_999, FeeTier::Retail),
            expected(base + 9_999, FeeTier::Retail)
        );
        assert_eq!(
            tiered_fee_cents(base + 9_999, FeeTier::Institutional),
            expected(base + 9_999, FeeTier::Institutional)
        );
    }

    #[test]
    fn edge_exhaustive_i128_oracle_sweep() {
        let mut samples: Vec<i64> = (0..=250).collect();
        for base in [
            10_000_i64,
            100_000,
            i64::MAX / 251,
            i64::MAX / 53,
            i64::MAX - 20_000,
        ] {
            for offset in [-10_000_i64, -189, -40, -1, 0, 1, 39, 40, 188, 189, 9_999] {
                if let Some(v) = base.checked_add(offset) {
                    if v >= 0 {
                        samples.push(v);
                    }
                }
            }
        }
        samples.push(i64::MAX);
        for amt in samples {
            for tier in [FeeTier::Retail, FeeTier::Institutional, FeeTier::ZeroFee] {
                assert_eq!(
                    tiered_fee_cents(amt, tier),
                    expected(amt, tier),
                    "sweep mismatch at amt={amt}, tier={tier:?}"
                );
            }
        }
    }
}
