#[cfg(test)]
#[allow(unused_imports, dead_code)]
mod local_tests_t08 {
    use super::*;

    const ONE: Decimal = 1_000_000_i64;

    #[test]
    fn test_layer1_base_fee() {
        assert_eq!(calc_base_fee(0), 0);
        assert_eq!(calc_base_fee(50 * ONE), 4 * ONE);
        assert_eq!(calc_base_fee(200 * ONE), 10 * ONE);
    }

    #[test]
    fn test_layer1_vip_discount_and_quota() {
        assert_eq!(calc_vip_discount(10 * ONE, CustomerTier::Standard), 0);
        assert_eq!(calc_vip_discount(10 * ONE, CustomerTier::Vip), 5 * ONE);
        assert!(validate_quota(2, 5));
        assert!(!validate_quota(5, 5));
    }

    #[test]
    fn test_layer2_quote_net_charge() {
        assert_eq!(quote_net_charge(200 * ONE, CustomerTier::Standard), 210 * ONE);
        assert_eq!(quote_net_charge(200 * ONE, CustomerTier::Vip), 205 * ONE);
    }

    #[test]
    fn test_layer2_apply_order_debit_ok_and_errors() {
        let w = Wallet {
            id: 1,
            balance: 300 * ONE,
        };
        let ok_order = OrderRecord {
            order_id: 1,
            subtotal: 200 * ONE,
            tier: CustomerTier::Vip,
            used_today: 1,
            daily_quota: 5,
        };
        assert_eq!(
            apply_order_debit(w, ok_order),
            Ok(Wallet {
                id: 1,
                balance: 95 * ONE,
            })
        );

        let quota_bad = OrderRecord {
            used_today: 5,
            ..ok_order
        };
        assert_eq!(
            apply_order_debit(w, quota_bad),
            Err(OrderError::QuotaExceeded)
        );

        let low_wallet = Wallet {
            id: 1,
            balance: 100 * ONE,
        };
        assert_eq!(
            apply_order_debit(low_wallet, ok_order),
            Err(OrderError::InsufficientBalance)
        );
    }

    #[test]
    fn test_layer3_batch_orders_valid() {
        let w = Wallet {
            id: 2,
            balance: 500 * ONE,
        };
        let o1 = OrderRecord {
            order_id: 10,
            subtotal: 100 * ONE,
            tier: CustomerTier::Standard,
            used_today: 0,
            daily_quota: 10,
        };
        let o2 = OrderRecord {
            order_id: 11,
            subtotal: 400 * ONE,
            tier: CustomerTier::Vip,
            used_today: 3,
            daily_quota: 10,
        };
        assert!(batch_orders_valid(w, vec![o1, o2]));
        assert!(batch_orders_valid(w, vec![]));
    }
}
