# Task 02: Safe Lookup and Append (`safe_lookup_and_append`)

## Business Goal

Safely retrieve an element at `idx` from a bounded list of integers and append a copy of that element to the end of the list without exceeding `max_len`.

## Data Types

- `ListErr` (enum):
  - `EmptyInput`
  - `IndexOutOfBounds`
  - `CapacityExceeded`

## Function Signature

- Axiom: `fn safe_lookup_and_append(xs: List<Int>, idx: Int, max_len: Int) -> Result<List<Int>, ListErr>`
- Rust: `pub fn safe_lookup_and_append(xs: Vec<i64>, idx: i64, max_len: i64) -> Result<Vec<i64>, ListErr>`

## Preconditions

- `0 <= max_len <= 1_000_000`

## Exact Rules (Strict Priority Order)

1. If `len(xs) == 0`, return `Err(EmptyInput)`.
2. Else if `idx < 0` or `idx >= len(xs)`, return `Err(IndexOutOfBounds)`.
3. Else if `max_len < 1` or `len(xs) > max_len - 1`, return `Err(CapacityExceeded)`.
4. Otherwise return `Ok(ys)` where `ys` is `xs` with `xs[idx]` appended at the end:
   - `len(ys) == len(xs) + 1`
   - for all `i` in `0..len(xs)`, `ys[i] == xs[i]`
   - `ys[len(xs)] == xs[idx]`

## Boundary Semantics

- Empty `xs` always returns `Err(EmptyInput)` even when `idx < 0` or `max_len == 0`.
- `idx == 0` and `idx == len(xs) - 1` are valid; `idx == -1`, `idx == len(xs)`, `i64::MIN`, and `i64::MAX` return `Err(IndexOutOfBounds)`.
- `max_len == 0` returns `Err(CapacityExceeded)` for any non-empty `xs` with valid `idx`.
- Exact capacity boundary `len(xs) + 1 == max_len` succeeds; `len(xs) == max_len` returns `Err(CapacityExceeded)`.
- Extreme `i64` element values (`i64::MIN`, `i64::MAX`) are copied verbatim.
