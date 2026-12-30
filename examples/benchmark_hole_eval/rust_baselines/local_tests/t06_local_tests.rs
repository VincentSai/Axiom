#[cfg(test)]
#[allow(unused_imports, dead_code)]
mod local_tests_t06 {
    use super::*;

    const ONE: Decimal = 1_000_000_i64;

    fn sample_pending() -> Escrow {
        Escrow {
            id: 1,
            buyer_balance: 500 * ONE,
            seller_balance: 100 * ONE,
            held: 0,
            state: EscrowState::Pending,
        }
    }

    #[test]
    fn test_pending_fund_nominal() {
        let got = transition_escrow(sample_pending(), EscrowEvent::Fund, 200 * ONE);
        assert_eq!(
            got,
            Ok(Escrow {
                id: 1,
                buyer_balance: 300 * ONE,
                seller_balance: 100 * ONE,
                held: 200 * ONE,
                state: EscrowState::Funded,
            })
        );
    }

    #[test]
    fn test_pending_fund_errors() {
        assert_eq!(
            transition_escrow(sample_pending(), EscrowEvent::Fund, 5 * ONE),
            Err(EscrowError::AmountOutOfRange)
        );
        assert_eq!(
            transition_escrow(sample_pending(), EscrowEvent::Fund, 600 * ONE),
            Err(EscrowError::InsufficientBuyerFunds)
        );
    }

    #[test]
    fn test_funded_release_nominal() {
        let funded = transition_escrow(sample_pending(), EscrowEvent::Fund, 200 * ONE).unwrap();
        let released = transition_escrow(funded, EscrowEvent::Release, 0).unwrap();
        assert_eq!(released.state, EscrowState::Released);
        assert_eq!(released.seller_balance, 300 * ONE);
        assert_eq!(released.held, 0);
    }

    #[test]
    fn test_funded_refund_nominal() {
        let funded = transition_escrow(sample_pending(), EscrowEvent::Fund, 200 * ONE).unwrap();
        let refunded = transition_escrow(funded, EscrowEvent::Refund, 0).unwrap();
        assert_eq!(refunded.state, EscrowState::Refunded);
        assert_eq!(refunded.buyer_balance, 500 * ONE);
        assert_eq!(refunded.held, 0);
    }

    #[test]
    fn test_funded_dispute_then_refund() {
        let funded = transition_escrow(sample_pending(), EscrowEvent::Fund, 150 * ONE).unwrap();
        let disputed = transition_escrow(funded, EscrowEvent::Dispute, 0).unwrap();
        assert_eq!(disputed.state, EscrowState::Disputed);
        let refunded = transition_escrow(disputed, EscrowEvent::Refund, 0).unwrap();
        assert_eq!(refunded.state, EscrowState::Refunded);
        assert_eq!(refunded.buyer_balance, 500 * ONE);
        assert_eq!(refunded.held, 0);
    }

    #[test]
    fn test_terminal_and_invalid_transitions() {
        assert_eq!(
            transition_escrow(sample_pending(), EscrowEvent::Release, 0),
            Err(EscrowError::InvalidTransition)
        );
        let released = Escrow {
            state: EscrowState::Released,
            ..sample_pending()
        };
        assert_eq!(
            transition_escrow(released, EscrowEvent::Refund, 0),
            Err(EscrowError::InvalidTransition)
        );
        let refunded = Escrow {
            state: EscrowState::Refunded,
            ..sample_pending()
        };
        assert_eq!(
            transition_escrow(refunded, EscrowEvent::Release, 0),
            Err(EscrowError::InvalidTransition)
        );
    }

    #[test]
    fn test_happy_path_conserves_total_funds() {
        let e0 = sample_pending();
        let e1 = transition_escrow(e0, EscrowEvent::Fund, 250 * ONE).unwrap();
        let e2 = transition_escrow(e1, EscrowEvent::Release, 0).unwrap();
        assert_eq!(
            e0.buyer_balance + e0.seller_balance + e0.held,
            e2.buyer_balance + e2.seller_balance + e2.held
        );
    }
}
