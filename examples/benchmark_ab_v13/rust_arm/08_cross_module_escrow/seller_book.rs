pub type Decimal = i64;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Account {
    pub id: i64,
    pub settled: Decimal,
    pub fee_paid: Decimal,
    pub active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Error {
    Inactive,
    SettledCapExceeded,
    FeeCapExceeded,
}
