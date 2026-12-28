pub type Decimal = i64;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Holding {
    pub asset_id: i64,
    pub qty: i64,
    pub unit_value: Decimal,
}

pub fn concat_books(mut base: Vec<Holding>, incoming: Vec<Holding>) -> Vec<Holding> {
    base.extend(incoming);
    base
}

pub fn append_lot(mut book: Vec<Holding>, lot: Holding) -> Vec<Holding> {
    book.push(lot);
    book
}

pub fn split_lot(lot: Holding, split_qty: i64) -> Vec<Holding> {
    if split_qty <= 0 || split_qty >= lot.qty {
        vec![lot]
    } else {
        vec![
            Holding { asset_id: lot.asset_id, qty: split_qty, unit_value: lot.unit_value },
            Holding { asset_id: lot.asset_id, qty: lot.qty - split_qty, unit_value: lot.unit_value },
        ]
    }
}
