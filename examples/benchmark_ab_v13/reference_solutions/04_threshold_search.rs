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
    if start == end {
        AlertLevel::NoSamples
    } else if (start..end).any(|i| readings[i as usize] >= crit_threshold) {
        AlertLevel::CriticalBreach
    } else if (start..end).any(|i| readings[i as usize] >= warn_threshold) {
        AlertLevel::WarningDetected
    } else {
        AlertLevel::AllNormal
    }
}
