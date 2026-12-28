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
    const MAX_BAL: i64 = 1_000_000_000 * 1_000_000;
    match slot {
        None => Ok(None),
        Some(None) => Err(LookupErr::CorruptRecord),
        Some(Some(units)) => match wallet {
            None => Ok(None),
            Some(w) => {
                if w.locked {
                    Err(LookupErr::AccountLocked)
                } else if units < 0 || unit_price < 0 {
                    Err(LookupErr::NegativeDelta)
                } else if units == 0 || unit_price == 0 {
                    Ok(Some(w))
                } else if unit_price > (MAX_BAL - w.balance) / units {
                    Err(LookupErr::BalanceOverflow)
                } else {
                    Ok(Some(Wallet {
                        balance: w.balance + unit_price * units,
                        ..w
                    }))
                }
            }
        },
    }
}
