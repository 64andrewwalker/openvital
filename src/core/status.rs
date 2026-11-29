use anyhow::Result;
use chrono::NaiveDate;
use serde::Serialize;
use serde_json::Value;

use crate::core::meal::MealSummary;
use crate::core::tz::{AppTz, checked_sub_days, validate_supported_date};
use crate::db::Database;
use crate::models::config::{Alerts, Config};

#[derive(Serialize)]
pub struct MedicationStatus {
    pub active_count: usize,
    pub adherent_today: usize,
    pub non_adherent_today: usize,
    pub as_needed: usize,
    pub missed: Vec<String>,
    pub overall_adherence_7d: Option<f64>,
}

#[derive(Serialize)]
pub struct StatusData {
    pub date: NaiveDate,
    pub timezone: String,
    pub profile: ProfileStatus,
    pub today: TodayStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meals: Option<MealSummary>,
    pub streaks: Streaks,
    pub consecutive_pain_alerts: Vec<ConsecutivePainAlert>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub medications: Option<MedicationStatus>,
}

#[derive(Serialize)]
pub struct ProfileStatus {
    pub height_cm: Option<f64>,
    pub latest_weight_kg: Option<f64>,
    pub bmi: Option<f64>,
    pub bmi_category: Option<&'static str>,
}

#[derive(Serialize)]
pub struct TodayStatus {
    pub logged: Vec<String>,
    pub pain_alerts: Vec<Value>,
}

#[derive(Debug, Serialize)]
pub struct Streaks {
    pub logging_days: u32,
}

#[derive(Debug, Serialize)]
pub struct ConsecutivePainAlert {
    pub metric_type: String,
    pub consecutive_days: u32,
    pub latest_value: f64,
}

/// Compute the daily status overview, respecting configured timezone.
pub fn compute(db: &Database, config: &Config) -> Result<StatusData> {
    let tz = config.resolve_tz()?;
    compute_for_date(db, config, tz.today(), &tz)
}

pub fn compute_for_date(
    db: &Database,
    config: &Config,
    today: NaiveDate,
    tz: &AppTz,
) -> Result<StatusData> {
    let entries = db.query_by_date_in_tz(today, tz)?;

    let logged: Vec<String> = entries.iter().map(|m| m.metric_type.clone()).collect();

    let latest_weight = db.query_by_type("weight", Some(1))?;
    let weight_val = latest_weight.first().map(|m| m.value);

    let bmi = match (config.profile.height_cm, weight_val) {
        (Some(h), Some(w)) => {
            let h_m = h / 100.0;
            Some((w / (h_m * h_m) * 10.0).round() / 10.0)
        }
        _ => None,
    };

    let bmi_category = bmi.map(|b| match b {
        b if b < 18.5 => "underweight",
        b if b < 25.0 => "normal",
        b if b < 30.0 => "overweight",
        _ => "obese",
    });

    let threshold = config.alerts.pain_threshold as f64;
    let pain_alerts: Vec<Value> = entries
        .iter()
        .filter(|m| {
            (m.metric_type == "pain" || m.metric_type == "soreness") && m.value >= threshold
        })
        .map(|m| {
            serde_json::json!({
                "type": m.metric_type,
                "value": m.value,
                "tags": m.tags,
            })
        })
        .collect();

    let streaks = compute_streaks_in_tz(db, today, tz)?;
    let consecutive_pain_alerts = check_consecutive_pain_in_tz(db, today, &config.alerts, tz)?;

    let meal_summary = crate::core::meal::summarize_date_in_tz(db, config, today, tz)?;
    let meals = if meal_summary.meal_count > 0 {
        Some(meal_summary)
    } else {
        None
    };

    // Compute medication status (using unified date-scoped eligibility and schedule)
    let medications =
        match crate::core::med::adherence_status_for_date_in_tz(db, None, 7, today, tz) {
            Ok(med_statuses) if !med_statuses.is_empty() => {
                let active_count = med_statuses.len();
                let mut adherent = 0;
                let mut non_adherent = 0;
                let mut as_needed_count = 0;
                let mut missed = Vec::new();

                for s in &med_statuses {
                    match s.adherent_today {
                        Some(true) => adherent += 1,
                        Some(false) => {
                            non_adherent += 1;
                            let taken = s.taken_today;
                            if let Some(req) = s.required_today {
                                missed.push(format!("{} ({}/{} taken)", s.name, taken, req));
                            } else {
                                missed.push(format!("{} ({} taken this week)", s.name, taken));
                            }
                        }
                        None => {
                            if s.frequency == "as_needed" {
                                as_needed_count += 1;
                            }
                        }
                    }
                }

                let adherence_values: Vec<f64> =
                    med_statuses.iter().filter_map(|s| s.adherence_7d).collect();
                let overall = if adherence_values.is_empty() {
                    None
                } else {
                    Some(adherence_values.iter().sum::<f64>() / adherence_values.len() as f64)
                };

                Some(MedicationStatus {
                    active_count,
                    adherent_today: adherent,
                    non_adherent_today: non_adherent,
                    as_needed: as_needed_count,
                    missed,
                    overall_adherence_7d: overall,
                })
            }
            _ => None,
        };

    Ok(StatusData {
        date: today,
        timezone: tz.name(),
        profile: ProfileStatus {
            height_cm: config.profile.height_cm,
            latest_weight_kg: weight_val,
            bmi,
            bmi_category,
        },
        today: TodayStatus {
            logged,
            pain_alerts,
        },
        meals,
        streaks,
        consecutive_pain_alerts,
        medications,
    })
}

/// Compute streak of consecutive days with any logged entry, ending at `today`.
pub fn compute_streaks(db: &Database, today: NaiveDate) -> Result<Streaks> {
    let tz = AppTz::system_local();
    compute_streaks_in_tz(db, today, &tz)
}

pub fn compute_streaks_in_tz(db: &Database, today: NaiveDate, tz: &AppTz) -> Result<Streaks> {
    validate_supported_date(today)?;
    let from = checked_sub_days(today, 365, "streak")?;
    let dates = db.distinct_entry_dates_in_tz(from, today, tz)?;

    let mut streak = 0u32;
    let mut check_date = today;
    for d in dates {
        if d == check_date {
            streak += 1;
            match checked_sub_days(check_date, 1, "streak") {
                Ok(prev) => check_date = prev,
                Err(_) => break,
            }
        } else {
            break;
        }
    }

    Ok(Streaks {
        logging_days: streak,
    })
}

/// Check if pain/soreness has been above threshold for N consecutive days.
pub fn check_consecutive_pain(
    db: &Database,
    today: NaiveDate,
    alerts: &Alerts,
) -> Result<Vec<ConsecutivePainAlert>> {
    let tz = AppTz::system_local();
    check_consecutive_pain_in_tz(db, today, alerts, &tz)
}

pub fn check_consecutive_pain_in_tz(
    db: &Database,
    today: NaiveDate,
    alerts: &Alerts,
    tz: &AppTz,
) -> Result<Vec<ConsecutivePainAlert>> {
    validate_supported_date(today)?;
    let threshold = alerts.pain_threshold as f64;
    let required_days = alerts.pain_consecutive_days as u32;
    let mut result = Vec::new();

    for pain_type in &["pain", "soreness"] {
        let mut consecutive = 0u32;
        let mut latest_value = 0.0f64;

        let from = checked_sub_days(today, 29, "pain_alert")?;
        let entries = db.query_all_in_tz(Some(pain_type), Some(from), Some(today), tz)?;

        let mut has_pain = [None; 30];
        for m in entries {
            if m.value >= threshold {
                let local_date = tz.date_of(m.timestamp);
                let diff = (today - local_date).num_days();
                if (0..30).contains(&diff) {
                    let idx = diff as usize;
                    let val = has_pain[idx].get_or_insert(f64::NEG_INFINITY);
                    if m.value > *val {
                        *val = m.value;
                    }
                }
            }
        }

        for (i, slot) in has_pain.iter().enumerate() {
            if let Some(max_val) = slot {
                consecutive += 1;
                if i == 0 {
                    latest_value = *max_val;
                }
            } else {
                break;
            }
        }

        if consecutive >= required_days {
            result.push(ConsecutivePainAlert {
                metric_type: pain_type.to_string(),
                consecutive_days: consecutive,
                latest_value,
            });
        }
    }

    Ok(result)
}
