use super::{safe_lookup_and_append, ListErr};

#[test]
fn nominal_append_selected() {
    assert_eq!(safe_lookup_and_append(vec![10, 20, 30], 1, 10), Ok(vec![10, 20, 30, 20]));
}

#[test]
fn nominal_empty() {
    assert_eq!(safe_lookup_and_append(vec![], 0, 10), Err(ListErr::EmptyInput));
}

#[test]
fn nominal_oob() {
    assert_eq!(safe_lookup_and_append(vec![10, 20], 5, 10), Err(ListErr::IndexOutOfBounds));
}
