#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ListErr {
    EmptyInput,
    IndexOutOfBounds,
    CapacityExceeded,
}

pub fn safe_lookup_and_append(mut xs: Vec<i64>, idx: i64, max_len: i64) -> Result<Vec<i64>, ListErr> {
    if xs.is_empty() {
        Err(ListErr::EmptyInput)
    } else if idx < 0 || idx >= xs.len() as i64 {
        Err(ListErr::IndexOutOfBounds)
    } else if max_len < 1 || xs.len() as i64 > max_len - 1 {
        Err(ListErr::CapacityExceeded)
    } else {
        let picked = xs[idx as usize];
        xs.push(picked);
        Ok(xs)
    }
}
