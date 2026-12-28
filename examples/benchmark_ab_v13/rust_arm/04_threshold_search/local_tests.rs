use super::{classify_window, AlertLevel};

#[test]
fn nominal_normal() {
    assert_eq!(classify_window(vec![10, 20, 30], 0, 3, 50, 80), AlertLevel::AllNormal);
}

#[test]
fn nominal_warning() {
    assert_eq!(classify_window(vec![10, 60, 30], 0, 3, 50, 80), AlertLevel::WarningDetected);
}

#[test]
fn nominal_critical() {
    assert_eq!(classify_window(vec![10, 90, 30], 0, 3, 50, 80), AlertLevel::CriticalBreach);
}
