pub type Decimal = i64;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Account {
    pub id: i64,
    pub available: Decimal,
    pub reserved: Decimal,
    pub frozen: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Error {
    Frozen,
    InsufficientReserved,
    ReserveCapExceeded,
}
