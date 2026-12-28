pub type Decimal = i64;

pub mod buyer_book;
pub mod seller_book;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EscrowErr {
    SameAccount,
    InvalidAmount,
    InvalidFee,
    BuyerError(buyer_book::Error),
    SellerError(seller_book::Error),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settlement {
    pub buyer: buyer_book::Account,
    pub seller: seller_book::Account,
    pub amount: Decimal,
    pub fee: Decimal,
}

pub fn settle_escrow(
    b: buyer_book::Account,
    s: seller_book::Account,
    amount: Decimal,
    fee: Decimal,
) -> Result<Settlement, EscrowErr> {
    const MAX_BAL: i64 = 1_000_000_000 * 1_000_000;
    const MAX_FEE: i64 = 1_000_000 * 1_000_000;
    if b.id == s.id {
        Err(EscrowErr::SameAccount)
    } else if amount <= 0 || amount > MAX_BAL {
        Err(EscrowErr::InvalidAmount)
    } else if fee < 0 || fee > MAX_FEE || fee > amount {
        Err(EscrowErr::InvalidFee)
    } else if b.frozen {
        Err(EscrowErr::BuyerError(buyer_book::Error::Frozen))
    } else if !s.active {
        Err(EscrowErr::SellerError(seller_book::Error::Inactive))
    } else if b.reserved < amount {
        Err(EscrowErr::BuyerError(buyer_book::Error::InsufficientReserved))
    } else if amount - fee > MAX_BAL - s.settled {
        Err(EscrowErr::SellerError(seller_book::Error::SettledCapExceeded))
    } else if fee > MAX_BAL - s.fee_paid {
        Err(EscrowErr::SellerError(seller_book::Error::FeeCapExceeded))
    } else {
        Ok(Settlement {
            buyer: buyer_book::Account {
                reserved: b.reserved - amount,
                ..b
            },
            seller: seller_book::Account {
                settled: s.settled + (amount - fee),
                fee_paid: s.fee_paid + fee,
                ..s
            },
            amount,
            fee,
        })
    }
}
