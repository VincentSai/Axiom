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
    let _ = (b, s, amount, fee);
    todo!("implement settle_escrow")
}
