use super::{split_lot, Holding};

const D: i64 = 1_000_000;

#[test]
fn nominal_split() {
    let lot = Holding { asset_id: 1, qty: 10, unit_value: 25 * D };
    assert_eq!(
        split_lot(lot, 4),
        vec![
            Holding { asset_id: 1, qty: 4, unit_value: 25 * D },
            Holding { asset_id: 1, qty: 6, unit_value: 25 * D },
        ]
    );
}

#[test]
fn nominal_non_positive_split_unchanged() {
    let lot = Holding { asset_id: 1, qty: 10, unit_value: 25 * D };
    assert_eq!(split_lot(lot, 0), vec![lot]);
}
