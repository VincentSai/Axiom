# Task 04: Threshold Detection Over Bounded Window (`classify_window`)

## Business Goal

Classify the alert level of telemetry readings inside the half-open index slice `[start, end)` against warning and critical thresholds.

## Data Types

- `AlertLevel` (enum):
  - `NoSamples`
  - `AllNormal`
  - `WarningDetected`
  - `CriticalBreach`

## Function Signature

- Axiom: `fn classify_window(readings: List<Int>, start: Int, end: Int, warn_threshold: Int, crit_threshold: Int) -> AlertLevel`
- Rust: `pub fn classify_window(readings: Vec<i64>, start: i64, end: i64, warn_threshold: i64, crit_threshold: i64) -> AlertLevel`

## Preconditions

- `0 <= start <= end <= len(readings) <= 100_000`
- `warn_threshold <= crit_threshold`

## Exact Rules (Strict Priority Order)

Consider **only** indices `i` with `start <= i < end`:

1. If `start == end`, return `NoSamples`.
2. Else if **there exists** `i` in `start..end` with `readings[i] >= crit_threshold`, return `CriticalBreach`.
3. Else if **there exists** `i` in `start..end` with `readings[i] >= warn_threshold`, return `WarningDetected`.
4. Otherwise (**for all** `i` in `start..end`, `readings[i] < warn_threshold`), return `AllNormal`.

## Boundary Semantics

- Readings at index `< start` or index `>= end` must be completely ignored.
- Threshold comparisons are inclusive (`>=`).
- If `warn_threshold == crit_threshold` and a reading equals it, `CriticalBreach` takes precedence over `WarningDetected`.
- An empty sub-window (`start == end`) inside a non-empty list must return `NoSamples`.
- Full signed `i64` readings and thresholds (including `i64::MIN` and `i64::MAX`) are supported.
