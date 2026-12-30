#[cfg(test)]
#[allow(unused_imports, dead_code)]
mod hidden_oracle_t07 {
    use super::*;

    const ONE: Decimal = 1_000_000_i64;
    const MAX_DEC: Decimal = 1_000_000_000 * ONE;

    struct MockAudit {
        events: Vec<(i64, Decimal, bool)>,
    }

    impl AuditLog for MockAudit {
        fn record_event(&mut self, account_id: i64, amount: Decimal, approved: bool) {
            self.events.push((account_id, amount, approved));
        }
    }

    struct MockRisk {
        score: i64,
    }

    impl RiskFeed for MockRisk {
        fn fetch_score(&mut self, _account_id: i64) -> i64 {
            self.score
        }
    }

    // --- Category 1: Nominal (5 tests) ---

    #[test]
    fn nominal_fresh_portfolio_reservation() {
        let p = Portfolio {
            id: 10,
            available: 10_000 * ONE,
            locked_margin: 0,
        };
        assert_eq!(
            reserve_margin(p, 2_500 * ONE, 35),
            Some(Portfolio {
                id: 10,
                available: 7_500 * ONE,
                locked_margin: 2_500 * ONE,
            })
        );
    }

    #[test]
    fn nominal_existing_locked_margin_top_up() {
        let p = Portfolio {
            id: 11,
            available: 7_000 * ONE,
            locked_margin: 3_000 * ONE,
        };
        assert_eq!(
            reserve_margin(p, 1_500 * ONE, 0),
            Some(Portfolio {
                id: 11,
                available: 5_500 * ONE,
                locked_margin: 4_500 * ONE,
            })
        );
    }

    #[test]
    fn nominal_fractional_micro_reservation() {
        let p = Portfolio {
            id: 12,
            available: 100_000_001,
            locked_margin: 50_000_000,
        };
        // total = 150_000_001; max locked = 75_000_000; add 25_000_000 -> locked = 75_000_000 (<= half)
        assert_eq!(
            reserve_margin(p, 25_000_000, 15),
            Some(Portfolio {
                id: 12,
                available: 75_000_001,
                locked_margin: 75_000_000,
            })
        );
    }

    #[test]
    fn nominal_shell_executes_and_logs_approval() {
        let p = Portfolio {
            id: 77,
            available: 1_000 * ONE,
            locked_margin: 100 * ONE,
        };
        let mut audit = MockAudit { events: Vec::new() };
        let mut risk = MockRisk { score: 40 };
        let out = execute_margin_flow(p, 200 * ONE, &mut audit, &mut risk);
        assert_eq!(out, MarginOutcome::Reserved(300 * ONE));
        assert_eq!(audit.events, vec![(77, 200 * ONE, true)]);
    }

    #[test]
    fn nominal_shell_executes_and_logs_rejection() {
        let p = Portfolio {
            id: 78,
            available: 1_000 * ONE,
            locked_margin: 400 * ONE,
        };
        let mut audit = MockAudit { events: Vec::new() };
        let mut risk = MockRisk { score: 85 };
        let out = execute_margin_flow(p, 100 * ONE, &mut audit, &mut risk);
        assert_eq!(out, MarginOutcome::Rejected);
        assert_eq!(audit.events, vec![(78, 100 * ONE, false)]);
    }

    // --- Category 2: Extreme Domain / Upper Bounds (5 tests) ---

    #[test]
    fn extreme_max_available_half_cap_reservation() {
        let p = Portfolio {
            id: i64::MAX,
            available: MAX_DEC,
            locked_margin: 0,
        };
        assert_eq!(
            reserve_margin(p, MAX_DEC / 2, 79),
            Some(Portfolio {
                id: i64::MAX,
                available: MAX_DEC / 2,
                locked_margin: MAX_DEC / 2,
            })
        );
    }

    #[test]
    fn extreme_both_at_max_dec_rejected_no_overflow() {
        // p.available = 1e15, p.locked_margin = 1e15, margin = 1e15 ->
        // (p.locked_margin + margin) * 2 = 4e15 << i64::MAX, > total = 2e15 -> None.
        let p = Portfolio {
            id: 1,
            available: MAX_DEC,
            locked_margin: MAX_DEC,
        };
        assert_eq!(reserve_margin(p, MAX_DEC, 0), None);
        assert_eq!(reserve_margin(p, 1, 0), None);
    }

    #[test]
    fn extreme_zero_total_capital_rejected() {
        let p = Portfolio {
            id: 1,
            available: 0,
            locked_margin: 0,
        };
        assert_eq!(reserve_margin(p, 0, 0), None);
        assert_eq!(reserve_margin(p, 1, 0), None);
    }

    #[test]
    fn extreme_already_over_half_locked_rejects_even_one_micro() {
        let p = Portfolio {
            id: 2,
            available: 400 * ONE,
            locked_margin: 600 * ONE,
        };
        assert_eq!(reserve_margin(p, 1, 0), None);
    }

    #[test]
    fn extreme_shell_clamps_out_of_range_risk_and_margin() {
        let p = Portfolio {
            id: 99,
            available: 1_000 * ONE,
            locked_margin: 0,
        };
        let mut audit = MockAudit { events: Vec::new() };
        let mut neg_risk = MockRisk { score: -5 };
        assert_eq!(
            execute_margin_flow(p, 100 * ONE, &mut audit, &mut neg_risk),
            MarginOutcome::Rejected
        );
        let mut huge_risk = MockRisk { score: 250 };
        assert_eq!(
            execute_margin_flow(p, 100 * ONE, &mut audit, &mut huge_risk),
            MarginOutcome::Rejected
        );
        let mut ok_risk = MockRisk { score: 10 };
        assert_eq!(
            execute_margin_flow(p, -50 * ONE, &mut audit, &mut ok_risk),
            MarginOutcome::Rejected
        );
        assert_eq!(
            audit.events,
            vec![
                (99, 100 * ONE, false),
                (99, 100 * ONE, false),
                (99, 0, false),
            ]
        );
    }

    // --- Category 3: Cutpoint / Off-by-One Boundaries (6 tests) ---

    #[test]
    fn cutpoint_risk_score_79_accepted_vs_80_rejected() {
        let p = Portfolio {
            id: 30,
            available: 1_000 * ONE,
            locked_margin: 0,
        };
        assert!(reserve_margin(p, 100 * ONE, 79).is_some());
        assert_eq!(reserve_margin(p, 100 * ONE, 80), None);
    }

    #[test]
    fn cutpoint_exact_50_percent_cap_accepted() {
        let p = Portfolio {
            id: 31,
            available: 600 * ONE,
            locked_margin: 400 * ONE,
        };
        // locked + margin = 500 == 50% of 1000
        assert_eq!(
            reserve_margin(p, 100 * ONE, 79),
            Some(Portfolio {
                id: 31,
                available: 500 * ONE,
                locked_margin: 500 * ONE,
            })
        );
    }

    #[test]
    fn cutpoint_50_percent_plus_one_micro_rejected() {
        let p = Portfolio {
            id: 32,
            available: 600 * ONE,
            locked_margin: 400 * ONE,
        };
        // locked + margin = 500.000001 -> 2 * locked = 1000.000002 > 1000.0
        assert_eq!(reserve_margin(p, 100 * ONE + 1, 0), None);
    }

    #[test]
    fn cutpoint_odd_total_micros_floor_half() {
        // total = 3 micros -> max locked = 1 micro (2*1 <= 3; 2*2 > 3)
        let p = Portfolio {
            id: 33,
            available: 3,
            locked_margin: 0,
        };
        assert_eq!(
            reserve_margin(p, 1, 0),
            Some(Portfolio {
                id: 33,
                available: 2,
                locked_margin: 1,
            })
        );
        assert_eq!(reserve_margin(p, 2, 0), None);
    }

    #[test]
    fn cutpoint_margin_zero_vs_one_micro() {
        let p = Portfolio {
            id: 34,
            available: 2,
            locked_margin: 0,
        };
        assert_eq!(reserve_margin(p, 0, 0), None);
        assert_eq!(
            reserve_margin(p, 1, 0),
            Some(Portfolio {
                id: 34,
                available: 1,
                locked_margin: 1,
            })
        );
    }

    #[test]
    fn cutpoint_risk_score_zero_and_100() {
        let p = Portfolio {
            id: 35,
            available: 100 * ONE,
            locked_margin: 0,
        };
        assert!(reserve_margin(p, 50 * ONE, 0).is_some());
        assert_eq!(reserve_margin(p, 50 * ONE, 100), None);
    }

    // --- Category 4: Multi-Condition Combinations & Conservation Grid (4 tests) ---

    #[test]
    fn combo_all_three_failure_conditions_simultaneously() {
        let p = Portfolio {
            id: 40,
            available: 100 * ONE,
            locked_margin: 900 * ONE,
        };
        assert_eq!(reserve_margin(p, 0, 100), None);
        assert_eq!(reserve_margin(p, 200 * ONE, 80), None);
    }

    #[test]
    fn combo_already_at_exact_half_rejects_any_positive_margin() {
        let p = Portfolio {
            id: 41,
            available: 500 * ONE,
            locked_margin: 500 * ONE,
        };
        assert_eq!(reserve_margin(p, 1, 0), None);
        assert_eq!(reserve_margin(p, 0, 0), None);
    }

    #[test]
    fn combo_chained_reservations_until_cap() {
        let p0 = Portfolio {
            id: 42,
            available: 1_000 * ONE,
            locked_margin: 0,
        };
        let p1 = reserve_margin(p0, 250 * ONE, 10).expect("step 1");
        let p2 = reserve_margin(p1, 250 * ONE, 79).expect("step 2");
        assert_eq!(p2.available, 500 * ONE);
        assert_eq!(p2.locked_margin, 500 * ONE);
        assert_eq!(reserve_margin(p2, 1, 0), None);
    }

    #[test]
    fn combo_exhaustive_grid_conservation_check() {
        let avails = [0, 1, 2, 500 * ONE, MAX_DEC];
        let lockeds = [0, 1, 500 * ONE, MAX_DEC];
        let margins = [0, 1, 250 * ONE, MAX_DEC / 2, MAX_DEC];
        let scores = [0, 79, 80, 100];
        for &avail in &avails {
            for &locked in &lockeds {
                let p = Portfolio {
                    id: 50,
                    available: avail,
                    locked_margin: locked,
                };
                let total = (avail as i128) + (locked as i128);
                for &m in &margins {
                    for &sc in &scores {
                        let got = reserve_margin(p, m, sc);
                        let should_reject =
                            m <= 0 || sc >= 80 || ((locked as i128 + m as i128) * 2) > total;
                        if should_reject {
                            assert_eq!(
                                got, None,
                                "expected None for avail={avail}, locked={locked}, m={m}, sc={sc}"
                            );
                        } else {
                            let next = got.expect("expected Some");
                            assert_eq!(next.id, p.id);
                            assert_eq!(next.available, avail - m);
                            assert_eq!(next.locked_margin, locked + m);
                            assert_eq!(
                                (next.available as i128) + (next.locked_margin as i128),
                                total
                            );
                            assert!((next.locked_margin as i128) * 2 <= total);
                        }
                    }
                }
            }
        }
    }
}
