use std::collections::HashSet;

use anyhow::Result;
use chrono::NaiveDate;

use crate::core::tz::{AppTz, checked_sub_days, validate_supported_date};
use crate::db::Database;
use crate::models::anomaly::{
    Anomaly, AnomalyPeriod, AnomalyResult, Baseline, Bounds, Severity, Threshold,
};

const MIN_DATA_POINTS: usize = 7;

/// Detect anomalies across one or all metric types (system local timezone).
pub fn detect(
    db: &Database,
    metric_type: Option<&str>,
    baseline_days: u32,
    threshold: Threshold,
) -> Result<AnomalyResult> {
    let tz = AppTz::system_local();
    detect_in_tz(db, metric_type, baseline_days, threshold, &tz)
}

/// Detect anomalies across one or all metric types in `tz`.
pub fn detect_in_tz(
    db: &Database,
    metric_type: Option<&str>,
    baseline_days: u32,
    threshold: Threshold,
    tz: &AppTz,
) -> Result<AnomalyResult> {
    detect_for_date_in_tz(db, metric_type, baseline_days, threshold, tz.today(), tz)
}

pub fn detect_for_date_in_tz(
    db: &Database,
    metric_type: Option<&str>,
    baseline_days: u32,
    threshold: Threshold,
    today: NaiveDate,
    tz: &AppTz,
) -> Result<AnomalyResult> {
    validate_supported_date(today)?;
    let baseline_start = checked_sub_days(today, baseline_days, "--days")?;

    let types_to_scan: Vec<String> = if let Some(t) = metric_type {
        vec![t.to_string()]
    } else {
        db.distinct_metric_types()?
    };

    let mut anomalies = Vec::new();
    let mut scanned_types = Vec::new();
    let mut clean_types = Vec::new();

    for metric in &types_to_scan {
        let entries = db.query_all_in_tz(Some(metric), Some(baseline_start), Some(today), tz)?;

        if entries.len() < MIN_DATA_POINTS {
            continue;
        }

        scanned_types.push(metric.clone());

        let baseline_values: Vec<f64> = entries
            .iter()
            .filter(|e| {
                let d = tz.date_of(e.timestamp);
                d >= baseline_start && d < today
            })
            .map(|e| e.value)
            .collect();

        if baseline_values.len() < MIN_DATA_POINTS {
            continue;
        }

        let baseline = compute_baseline(&baseline_values);
        let factor = threshold.factor();
        let lower = baseline.q1 - factor * baseline.iqr;
        let upper = baseline.q3 + factor * baseline.iqr;

        let today_entries: Vec<_> = entries
            .iter()
            .filter(|e| tz.date_of(e.timestamp) == today)
            .collect();

        if today_entries.is_empty() {
            continue;
        }

        let mut found_anomaly = false;
        for entry in &today_entries {
            if entry.value < lower || entry.value > upper {
                found_anomaly = true;
                let deviation = if entry.value > upper {
                    "above"
                } else {
                    "below"
                };

                let severity = compute_severity(entry.value, &baseline, deviation);

                let summary = format!(
                    "{} {:.1} is {} your normal range ({:.1}-{:.1})",
                    metric, entry.value, deviation, lower, upper
                );

                anomalies.push(Anomaly {
                    metric_type: metric.clone(),
                    value: entry.value,
                    timestamp: entry.timestamp,
                    baseline: baseline.clone(),
                    bounds: Bounds { lower, upper },
                    deviation: deviation.to_string(),
                    severity,
                    summary,
                });
            }
        }

        if !found_anomaly {
            clean_types.push(metric.clone());
        }
    }

    let summary = if anomalies.is_empty() {
        if scanned_types.is_empty() {
            "No metrics with sufficient data for anomaly detection.".to_string()
        } else {
            format!(
                "No anomalies detected across {} metric type(s).",
                scanned_types.len()
            )
        }
    } else {
        let types: Vec<&str> = anomalies
            .iter()
            .map(|a| a.metric_type.as_str())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        format!(
            "{} anomal{} detected across {} metric type(s). Affected: {}.",
            anomalies.len(),
            if anomalies.len() == 1 { "y" } else { "ies" },
            scanned_types.len(),
            types.join(", ")
        )
    };

    Ok(AnomalyResult {
        period: AnomalyPeriod {
            baseline_start: baseline_start.to_string(),
            baseline_end: today.to_string(),
            days: baseline_days,
        },
        threshold,
        anomalies,
        scanned_types,
        clean_types,
        summary,
    })
}

fn compute_baseline(values: &[f64]) -> Baseline {
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());

    let median = percentile(&sorted, 50.0);
    let q1 = percentile(&sorted, 25.0);
    let q3 = percentile(&sorted, 75.0);
    let iqr = q3 - q1;

    Baseline {
        q1,
        median,
        q3,
        iqr,
    }
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    if sorted.len() == 1 {
        return sorted[0];
    }
    let k = (p / 100.0) * (sorted.len() - 1) as f64;
    let f = k.floor() as usize;
    let c = k.ceil() as usize;
    if f == c {
        sorted[f]
    } else {
        sorted[f] + (k - f as f64) * (sorted[c] - sorted[f])
    }
}

fn compute_severity(value: f64, baseline: &Baseline, deviation: &str) -> Severity {
    let normalizer = baseline.iqr.max(baseline.median.abs() * 0.01).max(0.01);
    let distance = if deviation == "above" {
        (value - baseline.q3) / normalizer
    } else {
        (baseline.q1 - value) / normalizer
    };

    if distance > 2.0 {
        Severity::Alert
    } else if distance > 1.5 {
        Severity::Warning
    } else {
        Severity::Info
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_percentile_single_element() {
        assert_eq!(percentile(&[5.0], 50.0), 5.0);
        assert_eq!(percentile(&[5.0], 25.0), 5.0);
        assert_eq!(percentile(&[5.0], 75.0), 5.0);
    }

    #[test]
    fn test_percentile_empty() {
        assert_eq!(percentile(&[], 50.0), 0.0);
    }

    #[test]
    fn test_percentile_known_values() {
        let data = vec![10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0];
        assert!((percentile(&data, 25.0) - 25.0).abs() < 0.1);
        assert!((percentile(&data, 50.0) - 40.0).abs() < 0.1);
        assert!((percentile(&data, 75.0) - 55.0).abs() < 0.1);
    }

    #[test]
    fn test_percentile_two_elements() {
        let data = vec![10.0, 20.0];
        assert_eq!(percentile(&data, 0.0), 10.0);
        assert_eq!(percentile(&data, 50.0), 15.0);
        assert_eq!(percentile(&data, 100.0), 20.0);
    }

    #[test]
    fn test_compute_baseline_zero_iqr() {
        let b = compute_baseline(&[72.0, 72.0, 72.0, 72.0, 72.0, 72.0, 72.0]);
        assert_eq!(b.iqr, 0.0);
        assert_eq!(b.median, 72.0);
        assert_eq!(b.q1, 72.0);
        assert_eq!(b.q3, 72.0);
    }

    #[test]
    fn test_compute_baseline_normal() {
        let b = compute_baseline(&[10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0]);
        assert!(b.iqr > 0.0);
        assert!((b.median - 40.0).abs() < 0.1);
    }

    #[test]
    fn test_severity_zero_iqr_not_inflated() {
        let baseline = Baseline {
            q1: 72.0,
            median: 72.0,
            q3: 72.0,
            iqr: 0.0,
        };
        let severity = compute_severity(72.1, &baseline, "above");
        assert!(
            !matches!(severity, Severity::Alert),
            "tiny deviation from zero-IQR baseline should not be Alert"
        );
    }
}
