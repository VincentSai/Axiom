use super::{append_lot, concat_books, split_lot, Holding};

const D: i64 = 1_000_000;

#[test]
fn non_splitting_boundaries_and_extremes() {
    let lot = Holding { asset_id: 7, qty: 10, unit_value: 15 * D };
    for q in [i64::MIN, -1, 0, 10, 11, i64::MAX] {
        assert_eq!(split_lot(lot, q), vec![lot]);
    }
    let unit = Holding { asset_id: 8, qty: 1, unit_value: 1 };
    assert_eq!(split_lot(unit, 1), vec![unit]);
    assert_eq!(split_lot(unit, 0), vec![unit]);
}

#[test]
fn exact_split_order_and_one_qty_edges() {
    let lot = Holding { asset_id: 3, qty: 10, unit_value: 1 };
    assert_eq!(
        split_lot(lot, 1),
        vec![
            Holding { asset_id: 3, qty: 1, unit_value: 1 },
            Holding { asset_id: 3, qty: 9, unit_value: 1 },
        ]
    );
    assert_eq!(
        split_lot(lot, 9),
        vec![
            Holding { asset_id: 3, qty: 9, unit_value: 1 },
            Holding { asset_id: 3, qty: 1, unit_value: 1 },
        ]
    );
}

#[test]
fn max_value_conservation_and_book_helpers() {
    let max_lot = Holding { asset_id: 42, qty: 1_000_000, unit_value: 1000 * D };
    let parts = split_lot(max_lot, 333_333);
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0].qty, 333_333);
    assert_eq!(parts[1].qty, 666_667);
    assert_eq!(
        parts[0].qty * parts[0].unit_value + parts[1].qty * parts[1].unit_value,
        max_lot.qty * max_lot.unit_value
    );
    let book = append_lot(concat_books(vec![], parts.clone()), max_lot);
    assert_eq!(book, vec![parts[0], parts[1], max_lot]);
}
