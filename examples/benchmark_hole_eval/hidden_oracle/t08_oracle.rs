#[cfg(test)]
#[allow(unused_imports, dead_code)]
mod hidden_oracle_t08 {
    use super::*;

    const ONE: Decimal = 1_000_000_i64;
    const MAX_SUBTOTAL: Decimal = 1_000_000 * ONE;
    const MAX_FEE: Decimal = 50_000 * ONE;
    const MAX_WALLET: Decimal = 1_000_000_000 * ONE;

    // --- Category 1: Nominal Across All 3 DAG Layers (5 tests) ---

    #[test]
    fn nominal_layer1_calc_base_fee() {
        assert_eq!(calc_base_fee(0), 0);
        assert_eq!(calc_base_fee(25 * ONE), 4 * ONE);
        assert_eq!(calc_base_fee(400 * ONE), 20 * ONE);
    }

    #[test]
    fn nominal_layer1_calc_vip_discount() {
        assert_eq!(calc_vip_discount(0, CustomerTier::Vip), 0);
        assert_eq!(calc_vip_discount(0, CustomerTier::Standard), 0);
        assert_eq!(calc_vip_discount(4 * ONE, CustomerTier::Vip), 2 * ONE);
        assert_eq!(calc_vip_discount(4 * ONE, CustomerTier::Standard), 0);
    }

    #[test]
    fn nominal_layer1_validate_quota() {
        assert!(validate_quota(0, 1));
        assert!(validate_quota(9, 10));
        assert!(!validate_quota(10, 10));
        assert!(!validate_quota(25, 10));
    }

    #[test]
    fn nominal_layer2_quote_and_debit() {
        // subtotal=50.0d -> fee=4.0d -> Standard=54.0d, Vip=52.0d
        assert_eq!(quote_net_charge(50 * ONE, CustomerTier::Standard), 54 * ONE);
        assert_eq!(quote_net_charge(50 * ONE, CustomerTier::Vip), 52 * ONE);

        let w = Wallet {
            id: 7,
            balance: 100 * ONE,
        };
        let o = OrderRecord {
            order_id: 100,
            subtotal: 50 * ONE,
            tier: CustomerTier::Standard,
            used_today: 2,
            daily_quota: 10,
        };
        assert_eq!(
            apply_order_debit(w, o),
            Ok(Wallet {
                id: 7,
                balance: 46 * ONE,
            })
        );
    }

    #[test]
    fn nominal_layer3_batch_orders_valid() {
        let w = Wallet {
            id: 8,
            balance: 1_000 * ONE,
        };
        let orders = vec![
            OrderRecord {
                order_id: 1,
                subtotal: 0,
                tier: CustomerTier::Standard,
                used_today: 0,
                daily_quota: 1,
            },
            OrderRecord {
                order_id: 2,
                subtotal: 80 * ONE,
                tier: CustomerTier::Standard,
                used_today: 4,
                daily_quota: 5,
            },
            OrderRecord {
                order_id: 3,
                subtotal: 900 * ONE,
                tier: CustomerTier::Vip,
                used_today: 99,
                daily_quota: 100,
            },
        ];
        assert!(batch_orders_valid(w, orders));
    }

    // --- Category 2: Extreme Domain / Upper Bounds (6 tests) ---

    #[test]
    fn extreme_max_subtotal_base_fee_and_quote() {
        // subtotal = 1_000_000.0d -> base_fee = 50_000.0d -> vip_discount = 25_000.0d
        assert_eq!(calc_base_fee(MAX_SUBTOTAL), MAX_FEE);
        assert_eq!(calc_vip_discount(MAX_FEE, CustomerTier::Vip), 25_000 * ONE);
        assert_eq!(
            quote_net_charge(MAX_SUBTOTAL, CustomerTier::Standard),
            1_050_000 * ONE
        );
        assert_eq!(
            quote_net_charge(MAX_SUBTOTAL, CustomerTier::Vip),
            1_025_000 * ONE
        );
    }

    #[test]
    fn extreme_used_today_i64_max_rejected() {
        assert!(!validate_quota(i64::MAX, 10_000));
        assert!(!validate_quota(i64::MAX, 1));
    }

    #[test]
    fn extreme_max_wallet_and_max_ids_preserved() {
        let w = Wallet {
            id: i64::MAX,
            balance: MAX_WALLET,
        };
        let o = OrderRecord {
            order_id: i64::MAX,
            subtotal: MAX_SUBTOTAL,
            tier: CustomerTier::Standard,
            used_today: 9_999,
            daily_quota: 10_000,
        };
        assert_eq!(
            apply_order_debit(w, o),
            Ok(Wallet {
                id: i64::MAX,
                balance: MAX_WALLET - 1_050_000 * ONE,
            })
        );
    }

    #[test]
    fn extreme_zero_wallet_accepts_only_zero_subtotal() {
        let w = Wallet { id: 1, balance: 0 };
        let zero_order = OrderRecord {
            order_id: 1,
            subtotal: 0,
            tier: CustomerTier::Standard,
            used_today: 0,
            daily_quota: 1,
        };
        assert_eq!(apply_order_debit(w, zero_order), Ok(w));
        let micro_order = OrderRecord {
            subtotal: 1,
            ..zero_order
        };
        assert_eq!(
            apply_order_debit(w, micro_order),
            Err(OrderError::InsufficientBalance)
        );
    }

    #[test]
    fn extreme_empty_batch_always_true_even_with_zero_wallet() {
        let w = Wallet { id: 1, balance: 0 };
        assert!(batch_orders_valid(w, vec![]));
    }

    #[test]
    fn extreme_large_batch_single_bad_element_at_tail() {
        let w = Wallet {
            id: 9,
            balance: 200 * ONE,
        };
        let mut orders: Vec<OrderRecord> = (1..=50_i64)
            .map(|i| OrderRecord {
                order_id: i,
                subtotal: 100 * ONE,
                tier: CustomerTier::Vip,
                used_today: 0,
                daily_quota: 10,
            })
            .collect();
        assert!(batch_orders_valid(w, orders.clone()));
        // Make last element fail quota
        orders.last_mut().unwrap().used_today = 10;
        assert!(!batch_orders_valid(w, orders.clone()));
        // Fix quota, make last element fail balance
        orders.last_mut().unwrap().used_today = 0;
        orders.last_mut().unwrap().subtotal = 199 * ONE; // Standard/Vip charge > 200.0d
        assert!(!batch_orders_valid(w, orders));
    }

    // --- Category 3: Cutpoint / Off-by-One Boundaries (6 tests) ---

    #[test]
    fn cutpoint_base_fee_zero_vs_one_micro() {
        assert_eq!(calc_base_fee(0), 0);
        assert_eq!(calc_base_fee(1), 4 * ONE);
    }

    #[test]
    fn cutpoint_base_fee_100_threshold_minus_one_vs_exact() {
        // 99.999999d -> flat 4.0d; 100.0d -> 100.0d / 20 = 5.0d
        assert_eq!(calc_base_fee(100 * ONE - 1), 4 * ONE);
        assert_eq!(calc_base_fee(100 * ONE), 5 * ONE);
        assert_eq!(calc_base_fee(100 * ONE + 19), 5 * ONE);
        assert_eq!(calc_base_fee(100 * ONE + 20), 5 * ONE + 1);
    }

    #[test]
    fn cutpoint_vip_discount_odd_micro_floor_division() {
        assert_eq!(calc_vip_discount(1, CustomerTier::Vip), 0);
        assert_eq!(calc_vip_discount(2, CustomerTier::Vip), 1);
        assert_eq!(calc_vip_discount(3, CustomerTier::Vip), 1);
        assert_eq!(calc_vip_discount(5 * ONE + 1, CustomerTier::Vip), 2_500_000);
        assert_eq!(calc_vip_discount(5 * ONE + 1, CustomerTier::Standard), 0);
    }

    #[test]
    fn cutpoint_quota_strict_less_than() {
        assert!(validate_quota(0, 1));
        assert!(!validate_quota(1, 1));
        assert!(validate_quota(9_999, 10_000));
        assert!(!validate_quota(10_000, 10_000));
        assert!(!validate_quota(10_001, 10_000));
    }

    #[test]
    fn cutpoint_wallet_balance_exact_charge_vs_one_micro_short() {
        // subtotal = 100.0d, Vip -> fee = 5.0d, discount = 2.5d -> net = 102.5d
        let order = OrderRecord {
            order_id: 50,
            subtotal: 100 * ONE,
            tier: CustomerTier::Vip,
            used_today: 0,
            daily_quota: 5,
        };
        let exact_charge = 102_500_000_i64;
        assert_eq!(quote_net_charge(100 * ONE, CustomerTier::Vip), exact_charge);
        assert_eq!(
            apply_order_debit(
                Wallet {
                    id: 5,
                    balance: exact_charge,
                },
                order
            ),
            Ok(Wallet { id: 5, balance: 0 })
        );
        assert_eq!(
            apply_order_debit(
                Wallet {
                    id: 5,
                    balance: exact_charge - 1,
                },
                order
            ),
            Err(OrderError::InsufficientBalance)
        );
    }

    #[test]
    fn cutpoint_vip_discount_tips_affordability_over_standard() {
        // subtotal = 100.0d -> Standard = 105.0d, Vip = 102.5d
        // With balance = 103.0d: Vip passes, Standard fails!
        let w = Wallet {
            id: 6,
            balance: 103 * ONE,
        };
        let std_o = OrderRecord {
            order_id: 1,
            subtotal: 100 * ONE,
            tier: CustomerTier::Standard,
            used_today: 0,
            daily_quota: 5,
        };
        let vip_o = OrderRecord {
            tier: CustomerTier::Vip,
            ..std_o
        };
        assert_eq!(
            apply_order_debit(w, std_o),
            Err(OrderError::InsufficientBalance)
        );
        assert_eq!(
            apply_order_debit(w, vip_o),
            Ok(Wallet {
                id: 6,
                balance: 500_000,
            })
        );
        assert!(!batch_orders_valid(w, vec![std_o]));
        assert!(batch_orders_valid(w, vec![vip_o]));
    }

    // --- Category 4: Multi-Error Priority & Cross-Layer Consistency (5 tests) ---

    #[test]
    fn priority_quota_exceeded_beats_insufficient_balance() {
        let w = Wallet { id: 10, balance: 0 };
        let o = OrderRecord {
            order_id: 70,
            subtotal: MAX_SUBTOTAL,
            tier: CustomerTier::Standard,
            used_today: 5,
            daily_quota: 5,
        };
        assert_eq!(apply_order_debit(w, o), Err(OrderError::QuotaExceeded));
    }

    #[test]
    fn batch_rejects_bad_element_at_start_or_middle() {
        let w = Wallet {
            id: 11,
            balance: 200 * ONE,
        };
        let good = OrderRecord {
            order_id: 1,
            subtotal: 50 * ONE,
            tier: CustomerTier::Standard,
            used_today: 0,
            daily_quota: 5,
        };
        let bad_quota = OrderRecord {
            order_id: 2,
            used_today: 5,
            ..good
        };
        let bad_bal = OrderRecord {
            order_id: 3,
            subtotal: 500 * ONE,
            ..good
        };
        assert!(!batch_orders_valid(w, vec![bad_quota, good, good]));
        assert!(!batch_orders_valid(w, vec![good, bad_bal, good]));
        assert!(!batch_orders_valid(w, vec![good, good, bad_quota]));
    }

    #[test]
    fn batch_checks_each_order_independently_against_wallet_balance() {
        // Spec says `forall i: quote_net_charge(orders[i]) <= wallet.balance` (NOT cumulative sum).
        // Two orders each costing 105.0d against balance 150.0d: each <= 150.0d, sum = 210.0d > 150.0d.
        let w = Wallet {
            id: 12,
            balance: 150 * ONE,
        };
        let o1 = OrderRecord {
            order_id: 1,
            subtotal: 100 * ONE,
            tier: CustomerTier::Standard,
            used_today: 0,
            daily_quota: 2,
        };
        let o2 = OrderRecord { order_id: 2, ..o1 };
        assert!(batch_orders_valid(w, vec![o1, o2]));
    }

    #[test]
    fn cross_layer_quote_charge_matches_apply_order_debit_delta() {
        let w = Wallet {
            id: 13,
            balance: MAX_WALLET,
        };
        let subtotals = [0, 1, 50 * ONE, 100 * ONE - 1, 100 * ONE, 123_456_789, MAX_SUBTOTAL];
        for &sub in &subtotals {
            for tier in [CustomerTier::Standard, CustomerTier::Vip] {
                let fee = calc_base_fee(sub);
                let disc = calc_vip_discount(fee, tier);
                let charge = quote_net_charge(sub, tier);
                assert_eq!(charge, sub + fee - disc);
                assert!(charge >= sub && charge <= sub + fee);
                let o = OrderRecord {
                    order_id: 1,
                    subtotal: sub,
                    tier,
                    used_today: 0,
                    daily_quota: 10,
                };
                let next = apply_order_debit(w, o).expect("expected Ok");
                assert_eq!(next.id, w.id);
                assert_eq!(w.balance - next.balance, charge);
            }
        }
    }

    #[test]
    fn cross_layer_batch_equivalence_with_apply_order_debit() {
        let wallets = [
            Wallet { id: 1, balance: 0 },
            Wallet { id: 2, balance: 104 * ONE },
            Wallet { id: 3, balance: 105 * ONE },
        ];
        let orders = vec![
            OrderRecord {
                order_id: 1,
                subtotal: 100 * ONE,
                tier: CustomerTier::Standard,
                used_today: 0,
                daily_quota: 3,
            },
            OrderRecord {
                order_id: 2,
                subtotal: 100 * ONE,
                tier: CustomerTier::Vip,
                used_today: 2,
                daily_quota: 3,
            },
        ];
        for &w in &wallets {
            let all_ok = orders.iter().all(|&o| apply_order_debit(w, o).is_ok());
            assert_eq!(batch_orders_valid(w, orders.clone()), all_ok);
        }
    }
}
