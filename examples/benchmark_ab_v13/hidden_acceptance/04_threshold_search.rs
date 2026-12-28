use super::{classify_window, AlertLevel};

#[test]
fn empty_windows_and_spikes_outside_window() {
    assert_eq!(classify_window(vec![], 0, 0, 10, 20), AlertLevel::NoSamples);
    assert_eq!(classify_window(vec![100, 200, 300], 1, 1, 10, 20), AlertLevel::NoSamples);
    assert_eq!(classify_window(vec![999, 10, 19, 999], 1, 3, 20, 30), AlertLevel::AllNormal);
}

#[test]
fn exact_boundaries_and_equal_thresholds() {
    assert_eq!(classify_window(vec![49, 50, 79], 0, 3, 50, 80), AlertLevel::WarningDetected);
    assert_eq!(classify_window(vec![49, 50, 80], 0, 3, 50, 80), AlertLevel::CriticalBreach);
    assert_eq!(classify_window(vec![50], 0, 1, 50, 50), AlertLevel::CriticalBreach);
    assert_eq!(classify_window(vec![49], 0, 1, 50, 50), AlertLevel::AllNormal);
}

#[test]
fn subwindow_priority_first_and_last_element() {
    assert_eq!(classify_window(vec![100, 60, 10, 90, 5], 1, 4, 50, 80), AlertLevel::CriticalBreach);
    assert_eq!(classify_window(vec![100, 60, 10, 5, 90], 1, 4, 50, 80), AlertLevel::WarningDetected);
    assert_eq!(classify_window(vec![100, 49, 10, 5, 90], 1, 4, 50, 80), AlertLevel::AllNormal);
}

#[test]
fn negative_and_extreme_i64_values() {
    assert_eq!(
        classify_window(vec![i64::MIN, -100, -1], 0, 3, 0, i64::MAX),
        AlertLevel::AllNormal
    );
    assert_eq!(
        classify_window(vec![i64::MIN, -100, -1], 0, 3, i64::MIN, i64::MAX),
        AlertLevel::WarningDetected
    );
    assert_eq!(
        classify_window(vec![i64::MIN, i64::MAX], 1, 2, i64::MAX, i64::MAX),
        AlertLevel::CriticalBreach
    );
}
