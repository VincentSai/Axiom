use super::{safe_lookup_and_append, ListErr};

#[test]
fn empty_beats_oob_and_capacity() {
    assert_eq!(safe_lookup_and_append(vec![], -1, 0), Err(ListErr::EmptyInput));
    assert_eq!(safe_lookup_and_append(vec![], 0, 0), Err(ListErr::EmptyInput));
    assert_eq!(safe_lookup_and_append(vec![], i64::MAX, 100), Err(ListErr::EmptyInput));
}

#[test]
fn oob_beats_capacity_and_handles_extremes() {
    assert_eq!(safe_lookup_and_append(vec![1, 2], -1, 0), Err(ListErr::IndexOutOfBounds));
    assert_eq!(safe_lookup_and_append(vec![1, 2], 2, 0), Err(ListErr::IndexOutOfBounds));
    assert_eq!(safe_lookup_and_append(vec![42], i64::MIN, 5), Err(ListErr::IndexOutOfBounds));
    assert_eq!(safe_lookup_and_append(vec![42], i64::MAX, 5), Err(ListErr::IndexOutOfBounds));
}

#[test]
fn capacity_exact_boundaries() {
    assert_eq!(safe_lookup_and_append(vec![7, 8], 0, 0), Err(ListErr::CapacityExceeded));
    assert_eq!(safe_lookup_and_append(vec![7, 8], 0, 2), Err(ListErr::CapacityExceeded));
    assert_eq!(safe_lookup_and_append(vec![7, 8], 0, 3), Ok(vec![7, 8, 7]));
    assert_eq!(safe_lookup_and_append(vec![7, 8], 1, 3), Ok(vec![7, 8, 8]));
}

#[test]
fn preserves_prefix_and_extreme_elements() {
    assert_eq!(
        safe_lookup_and_append(vec![i64::MIN, 0, i64::MAX], 0, 4),
        Ok(vec![i64::MIN, 0, i64::MAX, i64::MIN])
    );
    assert_eq!(
        safe_lookup_and_append(vec![i64::MIN, 0, i64::MAX], 2, 4),
        Ok(vec![i64::MIN, 0, i64::MAX, i64::MAX])
    );
}
