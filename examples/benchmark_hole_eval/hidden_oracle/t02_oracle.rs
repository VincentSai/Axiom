#[cfg(test)]
#[allow(unused_imports, dead_code)]
mod hidden_oracle_t02 {
    use super::*;

    const ONE: Decimal = 1_000_000_i64;
    const MAX_UNIT_PRICE: Decimal = 100_000 * ONE;
    const GOLD_CUTPOINT: Decimal = 1_000 * ONE;
    const ENTERPRISE_CUTPOINT: Decimal = 5_000 * ONE;

    fn expected_quote(unit_price: Decimal, qty: i64, tier: Tier) -> Quote {
        let subtotal = ((unit_price as i128) * (qty as i128)) as i64;
        let bps: i128 = match tier {
            Tier::Standard => 0,
            Tier::Silver => 500,
            Tier::Gold => {
                if subtotal >= GOLD_CUTPOINT {
                    1500
                } else {
                    1000
                }
            }
            Tier::Enterprise => {
                if subtotal >= ENTERPRISE_CUTPOINT {
                    2500
                } else {
                    1500
                }
            }
        };
        let discount = (((subtotal as i128) * bps) / 10_000) as i64;
        Quote {
            subtotal,
            discount,
            final_due: subtotal - discount,
        }
    }

    // --- Category 1: Nominal (5 tests) ---

    #[test]
    fn nominal_standard_tier() {
        assert_eq!(
            build_quote(45 * ONE, 12, Tier::Standard),
            expected_quote(45 * ONE, 12, Tier::Standard)
        );
    }

    #[test]
    fn nominal_silver_tier() {
        assert_eq!(
            build_quote(120 * ONE, 5, Tier::Silver),
            expected_quote(120 * ONE, 5, Tier::Silver)
        );
    }

    #[test]
    fn nominal_gold_both_brackets() {
        assert_eq!(
            build_quote(80 * ONE, 10, Tier::Gold),
            Quote {
                subtotal: 800 * ONE,
                discount: 80 * ONE,
                final_due: 720 * ONE,
            }
        );
        assert_eq!(
            build_quote(250 * ONE, 8, Tier::Gold),
            Quote {
                subtotal: 2_000 * ONE,
                discount: 300 * ONE,
                final_due: 1_700 * ONE,
            }
        );
    }

    #[test]
    fn nominal_enterprise_both_brackets() {
        assert_eq!(
            build_quote(400 * ONE, 10, Tier::Enterprise),
            Quote {
                subtotal: 4_000 * ONE,
                discount: 600 * ONE,
                final_due: 3_400 * ONE,
            }
        );
        assert_eq!(
            build_quote(1_200 * ONE, 5, Tier::Enterprise),
            Quote {
                subtotal: 6_000 * ONE,
                discount: 1_500 * ONE,
                final_due: 4_500 * ONE,
            }
        );
    }

    #[test]
    fn nominal_fractional_micro_price() {
        assert_eq!(
            build_quote(19_990_000, 7, Tier::Silver),
            expected_quote(19_990_000, 7, Tier::Silver)
        );
    }

    // --- Category 2: Extreme Upper Domain Boundaries (5 tests) ---

    #[test]
    fn extreme_max_price_max_qty_enterprise() {
        // subtotal = 100_000_000.0d = 10^14 micros; 25% = 25_000_000.0d
        let q = build_quote(MAX_UNIT_PRICE, 1_000, Tier::Enterprise);
        assert_eq!(
            q,
            Quote {
                subtotal: 100_000_000 * ONE,
                discount: 25_000_000 * ONE,
                final_due: 75_000_000 * ONE,
            }
        );
    }

    #[test]
    fn extreme_max_price_max_qty_all_tiers() {
        for tier in [Tier::Standard, Tier::Silver, Tier::Gold, Tier::Enterprise] {
            assert_eq!(
                build_quote(MAX_UNIT_PRICE, 1_000, tier),
                expected_quote(MAX_UNIT_PRICE, 1_000, tier)
            );
        }
    }

    #[test]
    fn extreme_max_price_qty_one() {
        for tier in [Tier::Standard, Tier::Silver, Tier::Gold, Tier::Enterprise] {
            assert_eq!(
                build_quote(MAX_UNIT_PRICE, 1, tier),
                expected_quote(MAX_UNIT_PRICE, 1, tier)
            );
        }
    }

    #[test]
    fn extreme_one_micro_unit_price_max_qty() {
        for tier in [Tier::Standard, Tier::Silver, Tier::Gold, Tier::Enterprise] {
            assert_eq!(
                build_quote(1, 1_000, tier),
                expected_quote(1, 1_000, tier)
            );
        }
    }

    #[test]
    fn extreme_max_price_minus_one_micro_max_qty() {
        let p = MAX_UNIT_PRICE - 1;
        for tier in [Tier::Standard, Tier::Silver, Tier::Gold, Tier::Enterprise] {
            assert_eq!(build_quote(p, 1_000, tier), expected_quote(p, 1_000, tier));
        }
    }

    // --- Category 3: Cutpoint / Off-by-One Boundaries (6 tests) ---

    #[test]
    fn cutpoint_gold_exact_1000_inclusive() {
        // subtotal == 1000.0d must use 15%, NOT 10%.
        let q = build_quote(GOLD_CUTPOINT, 1, Tier::Gold);
        assert_eq!(q.subtotal, GOLD_CUTPOINT);
        assert_eq!(q.discount, 150 * ONE);
        assert_eq!(q.final_due, 850 * ONE);
    }

    #[test]
    fn cutpoint_gold_one_micro_below_1000() {
        // subtotal == 999.999999d must use 10%.
        let p = GOLD_CUTPOINT - 1;
        let q = build_quote(p, 1, Tier::Gold);
        assert_eq!(q.subtotal, p);
        assert_eq!(q.discount, 99_999_999);
        assert_eq!(q.final_due, p - 99_999_999);
    }

    #[test]
    fn cutpoint_enterprise_exact_5000_inclusive() {
        // subtotal == 5000.0d must use 25%, NOT 15%.
        let q = build_quote(ENTERPRISE_CUTPOINT, 1, Tier::Enterprise);
        assert_eq!(q.subtotal, ENTERPRISE_CUTPOINT);
        assert_eq!(q.discount, 1_250 * ONE);
        assert_eq!(q.final_due, 3_750 * ONE);
    }

    #[test]
    fn cutpoint_enterprise_one_micro_below_5000() {
        // subtotal == 4999.999999d must use 15%.
        let p = ENTERPRISE_CUTPOINT - 1;
        let q = build_quote(p, 1, Tier::Enterprise);
        assert_eq!(q.subtotal, p);
        assert_eq!(q.discount, 749_999_999);
        assert_eq!(q.final_due, p - 749_999_999);
    }

    #[test]
    fn cutpoint_threshold_reached_via_multiplication() {
        // Gold: 250.0d * 4 == 1000.0d -> 15%
        assert_eq!(build_quote(250 * ONE, 4, Tier::Gold).discount, 150 * ONE);
        // Enterprise: 25.0d * 200 == 5000.0d -> 25%
        assert_eq!(
            build_quote(25 * ONE, 200, Tier::Enterprise).discount,
            1_250 * ONE
        );
        // Enterprise: 25.0d * 199 == 4975.0d -> 15%
        assert_eq!(
            build_quote(25 * ONE, 199, Tier::Enterprise),
            expected_quote(25 * ONE, 199, Tier::Enterprise)
        );
    }

    #[test]
    fn cutpoint_micro_floor_rounding_thresholds() {
        // Silver 5%: 19 -> 0, 20 -> 1
        assert_eq!(build_quote(19, 1, Tier::Silver).discount, 0);
        assert_eq!(build_quote(20, 1, Tier::Silver).discount, 1);
        // Gold 10%: 9 -> 0, 10 -> 1
        assert_eq!(build_quote(9, 1, Tier::Gold).discount, 0);
        assert_eq!(build_quote(10, 1, Tier::Gold).discount, 1);
        // Enterprise 15%: 6 -> 0, 7 -> 1 (7 * 15 = 105 / 100 = 1)
        assert_eq!(build_quote(6, 1, Tier::Enterprise).discount, 0);
        assert_eq!(build_quote(7, 1, Tier::Enterprise).discount, 1);
    }

    // --- Category 4: Multi-Tier Invariants & Exhaustive Sweep (4 tests) ---

    #[test]
    fn edge_zero_inputs_all_tiers() {
        for tier in [Tier::Standard, Tier::Silver, Tier::Gold, Tier::Enterprise] {
            assert_eq!(
                build_quote(0, 0, tier),
                Quote {
                    subtotal: 0,
                    discount: 0,
                    final_due: 0,
                }
            );
            assert_eq!(
                build_quote(MAX_UNIT_PRICE, 0, tier),
                Quote {
                    subtotal: 0,
                    discount: 0,
                    final_due: 0,
                }
            );
            assert_eq!(
                build_quote(0, 1_000, tier),
                Quote {
                    subtotal: 0,
                    discount: 0,
                    final_due: 0,
                }
            );
        }
    }

    #[test]
    fn edge_tier_discount_ordering_every_bracket() {
        let prices = [
            100 * ONE,
            GOLD_CUTPOINT - 1,
            GOLD_CUTPOINT,
            ENTERPRISE_CUTPOINT - 1,
            ENTERPRISE_CUTPOINT,
            MAX_UNIT_PRICE,
        ];
        for &p in &prices {
            let s = build_quote(p, 1, Tier::Standard).discount;
            let si = build_quote(p, 1, Tier::Silver).discount;
            let g = build_quote(p, 1, Tier::Gold).discount;
            let e = build_quote(p, 1, Tier::Enterprise).discount;
            assert!(s <= si && si <= g && g <= e, "ordering violated at p={p}");
        }
    }

    #[test]
    fn edge_gold_and_enterprise_parity_in_mid_bracket() {
        // For subtotal in [1000.0d, 5000.0d), both Gold and Enterprise get 15%.
        for &sub in &[GOLD_CUTPOINT, 2_500 * ONE, ENTERPRISE_CUTPOINT - 1] {
            assert_eq!(
                build_quote(sub, 1, Tier::Gold),
                build_quote(sub, 1, Tier::Enterprise)
            );
        }
    }

    #[test]
    fn edge_exhaustive_grid_against_i128_oracle() {
        let prices = [
            0,
            1,
            19,
            20,
            999 * ONE,
            GOLD_CUTPOINT - 1,
            GOLD_CUTPOINT,
            GOLD_CUTPOINT + 1,
            ENTERPRISE_CUTPOINT - 1,
            ENTERPRISE_CUTPOINT,
            ENTERPRISE_CUTPOINT + 1,
            MAX_UNIT_PRICE,
        ];
        let qtys = [0, 1, 2, 5, 100, 1_000];
        for &p in &prices {
            for &qty in &qtys {
                for tier in [Tier::Standard, Tier::Silver, Tier::Gold, Tier::Enterprise] {
                    let got = build_quote(p, qty, tier);
                    let want = expected_quote(p, qty, tier);
                    assert_eq!(got, want, "mismatch p={p}, qty={qty}, tier={tier:?}");
                    assert!(got.subtotal >= 0);
                    assert!(got.discount >= 0 && got.discount <= got.subtotal);
                    assert_eq!(got.final_due, got.subtotal - got.discount);
                }
            }
        }
    }
}
