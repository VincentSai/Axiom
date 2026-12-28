#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ListErr {
    EmptyInput,
    IndexOutOfBounds,
    CapacityExceeded,
}

pub fn safe_lookup_and_append(xs: Vec<i64>, idx: i64, max_len: i64) -> Result<Vec<i64>, ListErr> {
    let _ = (xs, idx, max_len);
    todo!("implement safe_lookup_and_append")
}
