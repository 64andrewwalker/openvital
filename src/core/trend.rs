use anyhow::Result;
use chrono::{Datelike, NaiveDate};
use serde::Serialize;
use std::collections::BTreeMap;
use std::str::FromStr;

use crate::core::tz::AppTz;
use crate::db::Database;
use crate::models::metric::Category;

#[derive(Debug, Serialize)]
pub struct CorrelationResult {
    pub metric_a: String,
    pub metric_b: String,
    pub coefficient: f64,
    pub data_points: usize,
    pub interpretation: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TrendPeriod {
    Daily,
    Weekly,
    Monthly,
}

impl FromStr for TrendPeriod {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        match s {
            "daily" => Ok(Self::Daily),
            "weekly" => Ok(Self::Weekly),
            "monthly" => Ok(Self::Monthly),
            _ => anyhow::bail!("invalid period: {} (expected daily/weekly/monthly)", s),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct TrendResult {
    #[serde(rename = "type")]
    pub metric_type: String,
    pub period: String,
    pub data: Vec<PeriodData>,
    pub trend: TrendSummary,
}

#[derive(Debug, Clone, Serialize)]
pub struct PeriodData {
    pub label: String,
    pub avg: f64,
    pub min: f64,
    pub max: f64,
    pub count: u32,
}

#[derive(Debug, Serialize)]
pub struct TrendSummary {
    pub direction: String,
    pub rate: f64,
    pub rate_unit: String,
    pub projected_30d: Option<f64>,
}

/// Compute trend data for a metric type (system local timezone).
pub fn compute(
    db: &Database,
    metric_type: &str,
    period: TrendPeriod,
    last: Option<u32>,
) -> Result<TrendResult> {
    let tz = AppTz::system_local();
    compute_in_tz(db, metric_type, period, last, &tz)
}

/// Compute trend data for a metric type, classifying timestamps in `tz`.
///
/// For `calories_in`, combines disjoint daily meal calories with any legacy
/// `metrics.calories_in` entries (avoiding double-counting).
pub fn compute_in_tz(
    db: &Database,
    metric_type: &str,
    period: TrendPeriod,
    last: Option<u32>,
    tz: &AppTz,
) -> Result<TrendResult> {
    let all_entries = db.query_by_type_asc(metric_type, None)?;

    let has_non_med = all_entries
        .iter()
        .any(|e| e.category != Category::Medication);
    let entries: Vec<_> = if has_non_med {
        all_entries
            .into_iter()
            .filter(|e| e.category != Category::Medication)
            .collect()
    } else {
        all_entries
    };
    let is_medication = !has_non_med
        && entries
            .first()
            .is_some_and(|e| e.category == Category::Medication);

    let limit = last.unwrap_or(12) as usize;

    // Special disjoint union for `calories_in` when meals exist in DB.
    if metric_type == "calories_in" {
        let all_meals = db.query_all_meals()?;
        let has_meal_kcal = all_meals.iter().any(|m| m.kcal.is_some());
        if has_meal_kcal {
            // Sum disjoint sources per local day: legacy metrics.calories_in + meals.kcal
            let mut per_day: BTreeMap<NaiveDate, f64> = BTreeMap::new();
            for e in &entries {
                *per_day.entry(tz.date_of(e.timestamp)).or_insert(0.0) += e.value;
            }
            for m in &all_meals {
                if let Some(k) = m.kcal {
                    *per_day.entry(tz.date_of(m.timestamp)).or_insert(0.0) += k;
                }
            }
            let mut buckets: BTreeMap<String, Vec<f64>> = BTreeMap::new();
            for (date, daily_total) in per_day {
                let key = period_key(date, &period);
                buckets.entry(key).or_default().push(daily_total);
            }
            return Ok(build_trend_result(
                metric_type,
                &period,
                buckets,
                false,
                limit,
            ));
        }
    }

    if entries.is_empty() {
        return Ok(TrendResult {
            metric_type: metric_type.to_string(),
            period: period_label(&period),
            data: Vec::new(),
            trend: TrendSummary {
                direction: "stable".to_string(),
                rate: 0.0,
                rate_unit: format!("per {}", period_noun(&period)),
                projected_30d: None,
            },
        });
    }

    // Group entries by period bucket in `tz`
    let mut buckets: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    for entry in &entries {
        let date = tz.date_of(entry.timestamp);
        let key = period_key(date, &period);
        buckets.entry(key).or_default().push(entry.value);
    }

    Ok(build_trend_result(
        metric_type,
        &period,
        buckets,
        is_medication,
        limit,
    ))
}

fn build_trend_result(
    metric_type: &str,
    period: &TrendPeriod,
    buckets: BTreeMap<String, Vec<f64>>,
    is_medication: bool,
    limit: usize,
) -> TrendResult {
    let mut data: Vec<PeriodData> = buckets
        .into_iter()
        .map(|(label, values)| {
            let count = values.len() as u32;
            let sum: f64 = values.iter().sum();
            let avg = if is_medication {
                sum
            } else {
                sum / values.len() as f64
            };
            let min = values.iter().cloned().fold(f64::INFINITY, f64::min);
            let max = values.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
            PeriodData {
                label,
                avg,
                min,
                max,
                count,
            }
        })
        .collect();

    if data.len() > limit {
        let start = data.len() - limit;
        data = data[start..].to_vec();
    }

    let trend = compute_trend(&data, period);

    TrendResult {
        metric_type: metric_type.to_string(),
        period: period_label(period),
        data,
        trend,
    }
}

fn period_key(date: NaiveDate, period: &TrendPeriod) -> String {
    match period {
        TrendPeriod::Daily => date.format("%Y-%m-%d").to_string(),
        TrendPeriod::Weekly => {
            let iso = date.iso_week();
            format!("{}-W{:02}", iso.year(), iso.week())
        }
        TrendPeriod::Monthly => date.format("%Y-%m").to_string(),
    }
}

fn period_label(period: &TrendPeriod) -> String {
    match period {
        TrendPeriod::Daily => "daily".to_string(),
        TrendPeriod::Weekly => "weekly".to_string(),
        TrendPeriod::Monthly => "monthly".to_string(),
    }
}

fn period_noun(period: &TrendPeriod) -> &'static str {
    match period {
        TrendPeriod::Daily => "day",
        TrendPeriod::Weekly => "week",
        TrendPeriod::Monthly => "month",
    }
}

fn compute_trend(data: &[PeriodData], period: &TrendPeriod) -> TrendSummary {
    if data.len() < 2 {
        let last_val = data.first().map(|d| d.avg);
        return TrendSummary {
            direction: "stable".to_string(),
            rate: 0.0,
            rate_unit: format!("per {}", period_noun(period)),
            projected_30d: last_val,
        };
    }

    let n = data.len() as f64;
    let xs: Vec<f64> = (0..data.len()).map(|i| i as f64).collect();
    let ys: Vec<f64> = data.iter().map(|d| d.avg).collect();

    let sum_x: f64 = xs.iter().sum();
    let sum_y: f64 = ys.iter().sum();
    let sum_xy: f64 = xs.iter().zip(ys.iter()).map(|(x, y)| x * y).sum();
    let sum_xx: f64 = xs.iter().map(|x| x * x).sum();

    let slope = (n * sum_xy - sum_x * sum_y) / (n * sum_xx - sum_x * sum_x);

    let direction = if slope < -0.01 {
        "decreasing"
    } else if slope > 0.01 {
        "increasing"
    } else {
        "stable"
    };

    let rate = (slope * 10.0).round() / 10.0;

    let periods_in_30d = match period {
        TrendPeriod::Daily => 30.0,
        TrendPeriod::Weekly => 30.0 / 7.0,
        TrendPeriod::Monthly => 1.0,
    };
    let last_avg = ys.last().unwrap();
    let raw_projected = last_avg + slope * periods_in_30d;
    let (min_proj, max_proj) = if *last_avg >= 0.0 {
        ((last_avg * 0.5).max(0.0), last_avg * 1.5)
    } else {
        (last_avg * 1.5, last_avg * 0.5)
    };
    let projected = (raw_projected.clamp(min_proj, max_proj) * 10.0).round() / 10.0;

    TrendSummary {
        direction: direction.to_string(),
        rate,
        rate_unit: format!("per {}", period_noun(period)),
        projected_30d: Some(projected),
    }
}

/// Compute Pearson correlation between two metric types (system local timezone).
pub fn correlate(
    db: &Database,
    metric_a: &str,
    metric_b: &str,
    last_days: Option<u32>,
) -> Result<CorrelationResult> {
    let tz = AppTz::system_local();
    correlate_in_tz(db, metric_a, metric_b, last_days, &tz)
}

/// Compute Pearson correlation between two metric types using daily values in `tz`.
pub fn correlate_in_tz(
    db: &Database,
    metric_a: &str,
    metric_b: &str,
    last_days: Option<u32>,
    tz: &AppTz,
) -> Result<CorrelationResult> {
    let all_a = db.query_by_type_asc(metric_a, None)?;
    let all_b = db.query_by_type_asc(metric_b, None)?;

    let has_non_med_a = all_a.iter().any(|e| e.category != Category::Medication);
    let has_non_med_b = all_b.iter().any(|e| e.category != Category::Medication);
    let entries_a: Vec<_> = if has_non_med_a {
        all_a
            .into_iter()
            .filter(|e| e.category != Category::Medication)
            .collect()
    } else {
        all_a
    };
    let entries_b: Vec<_> = if has_non_med_b {
        all_b
            .into_iter()
            .filter(|e| e.category != Category::Medication)
            .collect()
    } else {
        all_b
    };

    let is_med_a = !has_non_med_a
        && entries_a
            .first()
            .is_some_and(|e| e.category == Category::Medication);
    let is_med_b = !has_non_med_b
        && entries_b
            .first()
            .is_some_and(|e| e.category == Category::Medication);

    let avg_a = daily_values(&entries_a, is_med_a, tz);
    let avg_b = daily_values(&entries_b, is_med_b, tz);

    let mut pairs: Vec<(f64, f64)> = Vec::new();
    let cutoff = last_days.map(|d| tz.today() - chrono::Duration::days(d as i64));

    for (date, val_a) in &avg_a {
        if let Some(cutoff_date) = cutoff
            && *date < cutoff_date
        {
            continue;
        }
        if let Some(val_b) = avg_b.get(date) {
            pairs.push((*val_a, *val_b));
        }
    }

    let n = pairs.len();
    if n < 3 {
        return Ok(CorrelationResult {
            metric_a: metric_a.to_string(),
            metric_b: metric_b.to_string(),
            coefficient: 0.0,
            data_points: n,
            interpretation: "insufficient data".to_string(),
        });
    }

    let sum_a: f64 = pairs.iter().map(|(a, _)| a).sum();
    let sum_b: f64 = pairs.iter().map(|(_, b)| b).sum();
    let sum_ab: f64 = pairs.iter().map(|(a, b)| a * b).sum();
    let sum_aa: f64 = pairs.iter().map(|(a, _)| a * a).sum();
    let sum_bb: f64 = pairs.iter().map(|(_, b)| b * b).sum();
    let nf = n as f64;

    let numerator = nf * sum_ab - sum_a * sum_b;
    let denominator = ((nf * sum_aa - sum_a * sum_a) * (nf * sum_bb - sum_b * sum_b)).sqrt();

    let coefficient = if denominator.abs() < 1e-10 {
        0.0
    } else {
        (numerator / denominator * 100.0).round() / 100.0
    };

    let base = match coefficient.abs() {
        r if r < 0.3 => "weak",
        r if r < 0.7 => "moderate",
        _ => "strong",
    };
    let interpretation = if n < 10 {
        format!("{} (low sample size: {} points)", base, n)
    } else {
        base.to_string()
    };

    Ok(CorrelationResult {
        metric_a: metric_a.to_string(),
        metric_b: metric_b.to_string(),
        coefficient,
        data_points: n,
        interpretation,
    })
}

fn daily_values(
    entries: &[crate::models::metric::Metric],
    use_sum: bool,
    tz: &AppTz,
) -> BTreeMap<NaiveDate, f64> {
    let mut day_sums: BTreeMap<NaiveDate, (f64, u32)> = BTreeMap::new();
    for e in entries {
        let date = tz.date_of(e.timestamp);
        let entry = day_sums.entry(date).or_insert((0.0, 0));
        entry.0 += e.value;
        entry.1 += 1;
    }
    day_sums
        .into_iter()
        .map(|(date, (sum, count))| {
            let val = if use_sum { sum } else { sum / count as f64 };
            (date, val)
        })
        .collect()
}
