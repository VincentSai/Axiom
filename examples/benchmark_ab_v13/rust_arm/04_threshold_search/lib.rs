#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AlertLevel {
    NoSamples,
    AllNormal,
    WarningDetected,
    CriticalBreach,
}

pub fn classify_window(
    readings: Vec<i64>,
    start: i64,
    end: i64,
    warn_threshold: i64,
    crit_threshold: i64,
) -> AlertLevel {
    let _ = (readings, start, end, warn_threshold, crit_threshold);
    todo!("implement classify_window")
}
