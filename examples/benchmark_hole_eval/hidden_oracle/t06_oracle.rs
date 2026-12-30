#[cfg(test)]
#[allow(unused_imports, dead_code)]
mod hidden_oracle_t06 {
    use super::*;

    const ONE: Decimal = 1_000_000_i64;
    const MIN_FUND: Decimal = 10 * ONE;
    const MAX_FUND: Decimal = 100_000_000 * ONE;
    const MAX_BAL: Decimal = 1_000_000_000 * ONE;

    fn total(e: Escrow) -> i128 {
        (e.buyer_balance as i128) + (e.seller_balance as i128) + (e.held as i128)
    }

    // --- Category 1: Nominal (5 tests) ---

    #[test]
    fn nominal_pending_to_funded() {
        let e = Escrow {
            id: 10,
            buyer_balance: 1_000 * ONE,
            seller_balance: 50 * ONE,
            held: 0,
            state: EscrowState::Pending,
        };
        let next = transition_escrow(e, EscrowEvent::Fund, 400 * ONE).unwrap();
        assert_eq!(
            next,
            Escrow {
                id: 10,
                buyer_balance: 600 * ONE,
                seller_balance: 50 * ONE,
                held: 400 * ONE,
                state: EscrowState::Funded,
            }
        );
        assert_eq!(total(next), total(e));
    }

    #[test]
    fn nominal_funded_to_disputed() {
        let e = Escrow {
            id: 11,
            buyer_balance: 600 * ONE,
            seller_balance: 50 * ONE,
            held: 400 * ONE,
            state: EscrowState::Funded,
        };
        let next = transition_escrow(e, EscrowEvent::Dispute, 0).unwrap();
        assert_eq!(next.state, EscrowState::Disputed);
        assert_eq!(next.buyer_balance, e.buyer_balance);
        assert_eq!(next.seller_balance, e.seller_balance);
        assert_eq!(next.held, e.held);
    }

    #[test]
    fn nominal_funded_to_released() {
        let e = Escrow {
            id: 12,
            buyer_balance: 600 * ONE,
            seller_balance: 50 * ONE,
            held: 400 * ONE,
            state: EscrowState::Funded,
        };
        let next = transition_escrow(e, EscrowEvent::Release, 0).unwrap();
        assert_eq!(
            next,
            Escrow {
                id: 12,
                buyer_balance: 600 * ONE,
                seller_balance: 450 * ONE,
                held: 0,
                state: EscrowState::Released,
            }
        );
    }

    #[test]
    fn nominal_funded_to_refunded() {
        let e = Escrow {
            id: 13,
            buyer_balance: 600 * ONE,
            seller_balance: 50 * ONE,
            held: 400 * ONE,
            state: EscrowState::Funded,
        };
        let next = transition_escrow(e, EscrowEvent::Refund, 0).unwrap();
        assert_eq!(
            next,
            Escrow {
                id: 13,
                buyer_balance: 1_000 * ONE,
                seller_balance: 50 * ONE,
                held: 0,
                state: EscrowState::Refunded,
            }
        );
    }

    #[test]
    fn nominal_disputed_to_released_and_refunded() {
        let d = Escrow {
            id: 14,
            buyer_balance: 200 * ONE,
            seller_balance: 300 * ONE,
            held: 500 * ONE,
            state: EscrowState::Disputed,
        };
        let rel = transition_escrow(d, EscrowEvent::Release, 0).unwrap();
        assert_eq!(
            rel,
            Escrow {
                id: 14,
                buyer_balance: 200 * ONE,
                seller_balance: 800 * ONE,
                held: 0,
                state: EscrowState::Released,
            }
        );
        let refd = transition_escrow(d, EscrowEvent::Refund, 0).unwrap();
        assert_eq!(
            refd,
            Escrow {
                id: 14,
                buyer_balance: 700 * ONE,
                seller_balance: 300 * ONE,
                held: 0,
                state: EscrowState::Refunded,
            }
        );
    }

    // --- Category 2: Extreme i64::MAX/i64::MIN & Upper Cap Boundaries (6 tests) ---

    #[test]
    fn extreme_amount_i64_min_and_max_rejected_on_fund() {
        let e = Escrow {
            id: i64::MAX,
            buyer_balance: MAX_BAL,
            seller_balance: 0,
            held: 0,
            state: EscrowState::Pending,
        };
        assert_eq!(
            transition_escrow(e, EscrowEvent::Fund, i64::MIN),
            Err(EscrowError::AmountOutOfRange)
        );
        assert_eq!(
            transition_escrow(e, EscrowEvent::Fund, i64::MAX),
            Err(EscrowError::AmountOutOfRange)
        );
    }

    #[test]
    fn extreme_pending_fund_exceeds_held_balance_cap() {
        let e = Escrow {
            id: 20,
            buyer_balance: MAX_FUND,
            seller_balance: 0,
            held: MAX_BAL - MIN_FUND + 1,
            state: EscrowState::Pending,
        };
        assert_eq!(
            transition_escrow(e, EscrowEvent::Fund, MIN_FUND),
            Err(EscrowError::BalanceLimitExceeded)
        );
    }

    #[test]
    fn extreme_funded_release_exceeds_seller_cap() {
        let e = Escrow {
            id: 21,
            buyer_balance: 0,
            seller_balance: MAX_BAL - 10 * ONE,
            held: 10 * ONE + 1,
            state: EscrowState::Funded,
        };
        assert_eq!(
            transition_escrow(e, EscrowEvent::Release, 0),
            Err(EscrowError::BalanceLimitExceeded)
        );
    }

    #[test]
    fn extreme_funded_refund_exceeds_buyer_cap() {
        let e = Escrow {
            id: 22,
            buyer_balance: MAX_BAL - 10 * ONE,
            seller_balance: 0,
            held: 10 * ONE + 1,
            state: EscrowState::Funded,
        };
        assert_eq!(
            transition_escrow(e, EscrowEvent::Refund, 0),
            Err(EscrowError::BalanceLimitExceeded)
        );
    }

    #[test]
    fn extreme_disputed_release_exceeds_seller_cap() {
        let e = Escrow {
            id: 23,
            buyer_balance: 0,
            seller_balance: MAX_BAL,
            held: 1,
            state: EscrowState::Disputed,
        };
        assert_eq!(
            transition_escrow(e, EscrowEvent::Release, 0),
            Err(EscrowError::BalanceLimitExceeded)
        );
    }

    #[test]
    fn extreme_disputed_refund_exceeds_buyer_cap() {
        let e = Escrow {
            id: 24,
            buyer_balance: MAX_BAL,
            seller_balance: 0,
            held: 1,
            state: EscrowState::Disputed,
        };
        assert_eq!(
            transition_escrow(e, EscrowEvent::Refund, 0),
            Err(EscrowError::BalanceLimitExceeded)
        );
    }

    // --- Category 3: Cutpoint / Off-by-One Boundaries (6 tests) ---

    #[test]
    fn cutpoint_min_fund_exact_10_inclusive_vs_minus_one_micro() {
        let e = Escrow {
            id: 30,
            buyer_balance: 100 * ONE,
            seller_balance: 0,
            held: 0,
            state: EscrowState::Pending,
        };
        assert_eq!(
            transition_escrow(e, EscrowEvent::Fund, MIN_FUND - 1),
            Err(EscrowError::AmountOutOfRange)
        );
        let ok = transition_escrow(e, EscrowEvent::Fund, MIN_FUND).unwrap();
        assert_eq!(ok.held, MIN_FUND);
        assert_eq!(ok.buyer_balance, 90 * ONE);
        assert_eq!(ok.state, EscrowState::Funded);
    }

    #[test]
    fn cutpoint_max_fund_exact_100m_inclusive_vs_plus_one_micro() {
        let e = Escrow {
            id: 31,
            buyer_balance: MAX_BAL,
            seller_balance: 0,
            held: 0,
            state: EscrowState::Pending,
        };
        assert_eq!(
            transition_escrow(e, EscrowEvent::Fund, MAX_FUND + 1),
            Err(EscrowError::AmountOutOfRange)
        );
        let ok = transition_escrow(e, EscrowEvent::Fund, MAX_FUND).unwrap();
        assert_eq!(ok.held, MAX_FUND);
        assert_eq!(ok.buyer_balance, MAX_BAL - MAX_FUND);
    }

    #[test]
    fn cutpoint_buyer_balance_exact_vs_one_micro_short() {
        let e = Escrow {
            id: 32,
            buyer_balance: 50 * ONE,
            seller_balance: 0,
            held: 0,
            state: EscrowState::Pending,
        };
        assert!(transition_escrow(e, EscrowEvent::Fund, 50 * ONE).is_ok());
        assert_eq!(
            transition_escrow(e, EscrowEvent::Fund, 50 * ONE + 1),
            Err(EscrowError::InsufficientBuyerFunds)
        );
    }

    #[test]
    fn cutpoint_pending_held_cap_exact_vs_plus_one_micro() {
        let e = Escrow {
            id: 33,
            buyer_balance: MAX_FUND,
            seller_balance: 0,
            held: MAX_BAL - MIN_FUND,
            state: EscrowState::Pending,
        };
        let ok = transition_escrow(e, EscrowEvent::Fund, MIN_FUND).unwrap();
        assert_eq!(ok.held, MAX_BAL);
        assert_eq!(
            transition_escrow(e, EscrowEvent::Fund, MIN_FUND + 1),
            Err(EscrowError::BalanceLimitExceeded)
        );
    }

    #[test]
    fn cutpoint_release_exact_seller_cap_allowed() {
        let e = Escrow {
            id: 34,
            buyer_balance: 0,
            seller_balance: MAX_BAL - 100 * ONE,
            held: 100 * ONE,
            state: EscrowState::Funded,
        };
        let ok = transition_escrow(e, EscrowEvent::Release, 0).unwrap();
        assert_eq!(ok.seller_balance, MAX_BAL);
        assert_eq!(ok.held, 0);
        assert_eq!(ok.state, EscrowState::Released);
    }

    #[test]
    fn cutpoint_refund_exact_buyer_cap_allowed_from_disputed() {
        let e = Escrow {
            id: 35,
            buyer_balance: MAX_BAL - 100 * ONE,
            seller_balance: 0,
            held: 100 * ONE,
            state: EscrowState::Disputed,
        };
        let ok = transition_escrow(e, EscrowEvent::Refund, 0).unwrap();
        assert_eq!(ok.buyer_balance, MAX_BAL);
        assert_eq!(ok.held, 0);
        assert_eq!(ok.state, EscrowState::Refunded);
    }

    // --- Category 4: Full 20-Cell Matrix, Priorities & Multi-Step Lifecycles (5 tests) ---

    #[test]
    fn matrix_all_13_invalid_transitions_rejected() {
        let base = Escrow {
            id: 40,
            buyer_balance: 500 * ONE,
            seller_balance: 100 * ONE,
            held: 50 * ONE,
            state: EscrowState::Pending,
        };
        let invalid_pairs = [
            (EscrowState::Pending, EscrowEvent::Dispute),
            (EscrowState::Pending, EscrowEvent::Release),
            (EscrowState::Pending, EscrowEvent::Refund),
            (EscrowState::Funded, EscrowEvent::Fund),
            (EscrowState::Disputed, EscrowEvent::Fund),
            (EscrowState::Disputed, EscrowEvent::Dispute),
            (EscrowState::Released, EscrowEvent::Fund),
            (EscrowState::Released, EscrowEvent::Dispute),
            (EscrowState::Released, EscrowEvent::Release),
            (EscrowState::Released, EscrowEvent::Refund),
            (EscrowState::Refunded, EscrowEvent::Fund),
            (EscrowState::Refunded, EscrowEvent::Dispute),
            (EscrowState::Refunded, EscrowEvent::Release),
            (EscrowState::Refunded, EscrowEvent::Refund),
        ];
        for (st, ev) in invalid_pairs {
            let e = Escrow { state: st, ..base };
            assert_eq!(
                transition_escrow(e, ev, 20 * ONE),
                Err(EscrowError::InvalidTransition),
                "expected InvalidTransition for ({st:?}, {ev:?})"
            );
            // Invalid transition must still hold even when amount is out of range.
            assert_eq!(
                transition_escrow(e, ev, -1),
                Err(EscrowError::InvalidTransition),
                "expected InvalidTransition for ({st:?}, {ev:?}) with amount=-1"
            );
        }
    }

    #[test]
    fn priority_fund_amount_out_of_range_beats_insufficient_and_cap() {
        let e = Escrow {
            id: 41,
            buyer_balance: 0,
            seller_balance: 0,
            held: MAX_BAL,
            state: EscrowState::Pending,
        };
        // amount < 10.0d, also > buyer_balance (0), also held + amount > MAX_BAL
        assert_eq!(
            transition_escrow(e, EscrowEvent::Fund, 5 * ONE),
            Err(EscrowError::AmountOutOfRange)
        );
        // amount > 100M, also > buyer_balance (0), also held + amount > MAX_BAL
        assert_eq!(
            transition_escrow(e, EscrowEvent::Fund, MAX_FUND + 1),
            Err(EscrowError::AmountOutOfRange)
        );
    }

    #[test]
    fn priority_fund_insufficient_buyer_beats_balance_limit() {
        let e = Escrow {
            id: 42,
            buyer_balance: 15 * ONE,
            seller_balance: 0,
            held: MAX_BAL,
            state: EscrowState::Pending,
        };
        // 20.0d is in range, > buyer_balance (15.0d), AND held + 20.0d > MAX_BAL.
        assert_eq!(
            transition_escrow(e, EscrowEvent::Fund, 20 * ONE),
            Err(EscrowError::InsufficientBuyerFunds)
        );
    }

    #[test]
    fn non_fund_valid_transitions_ignore_extreme_amount_arg() {
        let funded = Escrow {
            id: 43,
            buyer_balance: 100 * ONE,
            seller_balance: 200 * ONE,
            held: 50 * ONE,
            state: EscrowState::Funded,
        };
        for amt in [i64::MIN, -1, 0, i64::MAX] {
            let disp = transition_escrow(funded, EscrowEvent::Dispute, amt).unwrap();
            assert_eq!(disp.state, EscrowState::Disputed);
            let rel = transition_escrow(disp, EscrowEvent::Release, amt).unwrap();
            assert_eq!(rel.state, EscrowState::Released);
            assert_eq!(rel.seller_balance, 250 * ONE);
            let refd = transition_escrow(disp, EscrowEvent::Refund, amt).unwrap();
            assert_eq!(refd.state, EscrowState::Refunded);
            assert_eq!(refd.buyer_balance, 150 * ONE);
        }
    }

    #[test]
    fn lifecycle_pending_funded_disputed_released_conserves_funds() {
        let e0 = Escrow {
            id: 44,
            buyer_balance: 777 * ONE,
            seller_balance: 123 * ONE,
            held: 0,
            state: EscrowState::Pending,
        };
        let e1 = transition_escrow(e0, EscrowEvent::Fund, 333 * ONE).unwrap();
        let e2 = transition_escrow(e1, EscrowEvent::Dispute, 0).unwrap();
        let e3 = transition_escrow(e2, EscrowEvent::Release, 0).unwrap();
        assert_eq!(e3.state, EscrowState::Released);
        assert_eq!(e3.id, 44);
        assert_eq!(e3.buyer_balance, 444 * ONE);
        assert_eq!(e3.seller_balance, 456 * ONE);
        assert_eq!(e3.held, 0);
        assert_eq!(total(e0), total(e3));
        assert_eq!(
            transition_escrow(e3, EscrowEvent::Refund, 0),
            Err(EscrowError::InvalidTransition)
        );
    }
}
