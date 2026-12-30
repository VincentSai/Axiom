// Reference Rust implementation for T06 (`transition_escrow`).
// Matches the exact ABI emitted by `axiom emit-rust`.

pub type Decimal = i64;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EscrowState {
    Pending,
    Funded,
    Disputed,
    Released,
    Refunded,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EscrowEvent {
    Fund,
    Dispute,
    Release,
    Refund,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EscrowError {
    InvalidTransition,
    AmountOutOfRange,
    InsufficientBuyerFunds,
    BalanceLimitExceeded,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Escrow {
    pub id: i64,
    pub buyer_balance: Decimal,
    pub seller_balance: Decimal,
    pub held: Decimal,
    pub state: EscrowState,
}

pub fn transition_escrow(
    e: Escrow,
    event: EscrowEvent,
    amount: Decimal,
) -> Result<Escrow, EscrowError> {
    const MIN_FUND: Decimal = 10_000_000_i64;
    const MAX_FUND: Decimal = 100_000_000_000_000_i64;
    const MAX_BAL: Decimal = 1_000_000_000_000_000_i64;

    match e.state {
        EscrowState::Pending => match event {
            EscrowEvent::Fund => {
                if !(MIN_FUND..=MAX_FUND).contains(&amount) {
                    Err(EscrowError::AmountOutOfRange)
                } else if amount > e.buyer_balance {
                    Err(EscrowError::InsufficientBuyerFunds)
                } else if e.held + amount > MAX_BAL {
                    Err(EscrowError::BalanceLimitExceeded)
                } else {
                    Ok(Escrow {
                        id: e.id,
                        buyer_balance: e.buyer_balance - amount,
                        seller_balance: e.seller_balance,
                        held: e.held + amount,
                        state: EscrowState::Funded,
                    })
                }
            }
            EscrowEvent::Dispute | EscrowEvent::Release | EscrowEvent::Refund => {
                Err(EscrowError::InvalidTransition)
            }
        },
        EscrowState::Funded => match event {
            EscrowEvent::Fund => Err(EscrowError::InvalidTransition),
            EscrowEvent::Dispute => Ok(Escrow {
                id: e.id,
                buyer_balance: e.buyer_balance,
                seller_balance: e.seller_balance,
                held: e.held,
                state: EscrowState::Disputed,
            }),
            EscrowEvent::Release => {
                if e.seller_balance + e.held > MAX_BAL {
                    Err(EscrowError::BalanceLimitExceeded)
                } else {
                    Ok(Escrow {
                        id: e.id,
                        buyer_balance: e.buyer_balance,
                        seller_balance: e.seller_balance + e.held,
                        held: 0,
                        state: EscrowState::Released,
                    })
                }
            }
            EscrowEvent::Refund => {
                if e.buyer_balance + e.held > MAX_BAL {
                    Err(EscrowError::BalanceLimitExceeded)
                } else {
                    Ok(Escrow {
                        id: e.id,
                        buyer_balance: e.buyer_balance + e.held,
                        seller_balance: e.seller_balance,
                        held: 0,
                        state: EscrowState::Refunded,
                    })
                }
            }
        },
        EscrowState::Disputed => match event {
            EscrowEvent::Fund | EscrowEvent::Dispute => Err(EscrowError::InvalidTransition),
            EscrowEvent::Release => {
                if e.seller_balance + e.held > MAX_BAL {
                    Err(EscrowError::BalanceLimitExceeded)
                } else {
                    Ok(Escrow {
                        id: e.id,
                        buyer_balance: e.buyer_balance,
                        seller_balance: e.seller_balance + e.held,
                        held: 0,
                        state: EscrowState::Released,
                    })
                }
            }
            EscrowEvent::Refund => {
                if e.buyer_balance + e.held > MAX_BAL {
                    Err(EscrowError::BalanceLimitExceeded)
                } else {
                    Ok(Escrow {
                        id: e.id,
                        buyer_balance: e.buyer_balance + e.held,
                        seller_balance: e.seller_balance,
                        held: 0,
                        state: EscrowState::Refunded,
                    })
                }
            }
        },
        EscrowState::Released | EscrowState::Refunded => Err(EscrowError::InvalidTransition),
    }
}
