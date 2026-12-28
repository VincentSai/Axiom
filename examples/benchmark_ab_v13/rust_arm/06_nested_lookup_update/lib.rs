pub type Decimal = i64;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LookupErr {
    CorruptRecord,
    AccountLocked,
    NegativeDelta,
    BalanceOverflow,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wallet {
    pub id: i64,
    pub balance: Decimal,
    pub locked: bool,
}

pub fn resolve_and_credit(
    slot: Option<Option<i64>>,
    wallet: Option<Wallet>,
    unit_price: Decimal,
) -> Result<Option<Wallet>, LookupErr> {
    let _ = (slot, wallet, unit_price);
    todo!("implement resolve_and_credit")
}
