// Naive buggy Rust implementation for T06 (`transition_escrow`).
// Demonstrates the False-Positive Trap: passes typical developer local tests,
// but contains three realistic state-machine bugs caught by `hidden_oracle`:
//   1. Off-by-one cutpoint `amount <= 10.0d` instead of `amount < 10.0d`.
//   2. Rejects `Disputed + Release` as `InvalidTransition` (assumes disputes only refund).
//   3. Omits `BalanceLimitExceeded` checks on `Release` / `Refund` / `Fund`.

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

    match e.state {
        EscrowState::Pending => match event {
            EscrowEvent::Fund => {
                // Bug 1: off-by-one (`<=` instead of `<`).
                if amount <= MIN_FUND || amount > MAX_FUND {
                    Err(EscrowError::AmountOutOfRange)
                } else if amount > e.buyer_balance {
                    Err(EscrowError::InsufficientBuyerFunds)
                } else {
                    // Bug 3a: omits `e.held + amount > MAX_BAL` check.
                    Ok(Escrow {
                        id: e.id,
                        buyer_balance: e.buyer_balance - amount,
                        seller_balance: e.seller_balance,
                        held: e.held + amount,
                        state: EscrowState::Funded,
                    })
                }
            }
            _ => Err(EscrowError::InvalidTransition),
        },
        EscrowState::Funded => match event {
            EscrowEvent::Dispute => Ok(Escrow {
                state: EscrowState::Disputed,
                ..e
            }),
            // Bug 3b: omits `BalanceLimitExceeded` check.
            EscrowEvent::Release => Ok(Escrow {
                seller_balance: e.seller_balance + e.held,
                held: 0,
                state: EscrowState::Released,
                ..e
            }),
            EscrowEvent::Refund => Ok(Escrow {
                buyer_balance: e.buyer_balance + e.held,
                held: 0,
                state: EscrowState::Refunded,
                ..e
            }),
            EscrowEvent::Fund => Err(EscrowError::InvalidTransition),
        },
        EscrowState::Disputed => match event {
            // Bug 2: forgets `Disputed + Release` transition!
            EscrowEvent::Refund => Ok(Escrow {
                buyer_balance: e.buyer_balance + e.held,
                held: 0,
                state: EscrowState::Refunded,
                ..e
            }),
            _ => Err(EscrowError::InvalidTransition),
        },
        EscrowState::Released | EscrowState::Refunded => Err(EscrowError::InvalidTransition),
    }
}
