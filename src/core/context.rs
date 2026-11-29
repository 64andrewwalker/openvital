use std::collections::{BTreeMap, HashMap};

use anyhow::Result;
use chrono::{DateTime, NaiveDate, Utc};
use serde::Serialize;

use crate::core::anomaly;
use crate::core::meal::{self, MealSummary};
use crate::core::med::DueMedication;
use crate::core::status;
use crate::core::tz::{AppTz, checked_sub_days, validate_supported_date};
use crate::db::Database;
use crate::models::anomaly::{Anomaly, Threshold};
use crate::models::config::{Config, Profile};
use crate::models::note::{Note, NoteCategory};

const CONTEXT_RECENT_NOTES_LIMIT: usize = 10;
const CONTEXT_NOTE_MAX_CHARS: usize = 280;
const CONTEXT_NOTE_MAX_TAGS: usize = 8;
const CONTEXT_NOTE_MAX_TAG_CHARS: usize = 64;
const CONTEXT_NOTES_MAX_BYTES: usize = 3072;

#[derive(Debug, Clone, Serialize)]
pub struct ContextNote {
    pub id: String,
    pub timestamp: DateTime<Utc>,
    pub category: NoteCategory,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

#[derive(Debug, Serialize)]
pub struct ContextResult {
    pub generated_at: String,
    pub timezone: String,
    pub period: ContextPeriod,
    pub profile: Profile,
    pub summary: String,
    pub metrics: HashMap<String, MetricContext>,
    pub nutrition: MealSummary,
    pub goals: Vec<GoalContext>,
    pub medications: Option<MedicationContext>,
    pub notes: Vec<ContextNote>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub notes_truncated: bool,
    pub streaks: status::Streaks,
    pub alerts: Vec<AlertItem>,
    pub anomalies: Vec<Anomaly>,
}

#[derive(Debug, Serialize)]
pub struct ContextPeriod {
    pub start: String,
    pub end: String,
    pub days: u32,
}

#[derive(Debug, Serialize)]
pub struct MetricContext {
    pub latest: Option<LatestValue>,
    pub trend: Option<TrendInfo>,
    pub stats: MetricStats,
    pub summary: String,
}

#[derive(Debug, Serialize)]
pub struct LatestValue {
    pub value: f64,
    pub unit: String,
    pub timestamp: String,
}

#[derive(Debug, Serialize)]
pub struct TrendInfo {
    pub direction: String,
    pub rate: f64,
    pub rate_unit: String,
}

#[derive(Debug, Serialize)]
pub struct MetricStats {
    pub min: f64,
    pub max: f64,
    pub avg: f64,
    pub count: u32,
}

#[derive(Debug, Serialize)]
pub struct GoalContext {
    pub metric_type: String,
    pub target: f64,
    pub direction: String,
    pub timeframe: String,
    pub current: Option<f64>,
    pub is_met: bool,
    pub summary: String,
}

#[derive(Debug, Serialize)]
pub struct MedicationContext {
    pub active_count: usize,
    pub adherence_today: f64,
    pub adherence_7d: Option<f64>,
    pub medications: Vec<MedBrief>,
    pub due: Vec<DueMedication>,
    pub summary: String,
}

#[derive(Debug, Serialize)]
pub struct MedBrief {
    pub name: String,
    pub adherent_today: Option<bool>,
    pub adherence_7d: Option<f64>,
    pub streak: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub schedule: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timing: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stock: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refill_at: Option<i64>,
    pub low_stock: bool,
}

#[derive(Debug, Serialize)]
pub struct AlertItem {
    #[serde(rename = "type")]
    pub alert_type: String,
    pub message: String,
}

/// Compute the full health context briefing in the configured timezone.
pub fn compute(
    db: &Database,
    config: &Config,
    days: u32,
    type_filter: Option<&[&str]>,
) -> Result<ContextResult> {
    let tz = config.resolve_tz()?;
    compute_for_date(db, config, days, type_filter, tz.today(), &tz)
}

pub fn compute_for_date(
    db: &Database,
    config: &Config,
    days: u32,
    type_filter: Option<&[&str]>,
    today: NaiveDate,
    tz: &AppTz,
) -> Result<ContextResult> {
    validate_supported_date(today)?;
    let start_date = checked_sub_days(today, days, "--days")?;
    let now = chrono::Utc::now();

    // 1. Get all distinct metric types
    let all_types = db.distinct_metric_types()?;
    let types: Vec<&str> = if let Some(filter) = type_filter {
        all_types
            .iter()
            .filter(|t| filter.contains(&t.as_str()))
            .map(|t| t.as_str())
            .collect()
    } else {
        all_types.iter().map(|t| t.as_str()).collect()
    };

    // 2. Build per-metric context
    let mut metrics = HashMap::new();
    for metric_type in &types {
        let entries = db.query_all_in_tz(Some(metric_type), Some(start_date), Some(today), tz)?;
        if entries.is_empty() {
            continue;
        }

        let latest = entries.last().map(|e| LatestValue {
            value: e.value,
            unit: e.unit.clone(),
            timestamp: e.timestamp.to_rfc3339(),
        });

        let values: Vec<f64> = entries.iter().map(|e| e.value).collect();
        let count = values.len() as u32;
        let sum: f64 = values.iter().sum();
        let min = values.iter().cloned().fold(f64::INFINITY, f64::min);
        let max = values.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        let raw_avg = sum / values.len() as f64;
        let avg = (raw_avg * 10.0).round() / 10.0;

        let stats = MetricStats {
            min,
            max,
            avg,
            count,
        };

        let trend = if count >= 2 {
            Some(compute_windowed_trend(&entries, tz))
        } else {
            None
        };

        let summary = generate_metric_summary(metric_type, &latest, &trend, &stats);

        metrics.insert(
            metric_type.to_string(),
            MetricContext {
                latest,
                trend,
                stats,
                summary,
            },
        );
    }

    // 3. Today's structured nutrition & budget summary (disjoint from legacy calories_in)
    let nutrition = meal::summarize_date_in_tz(db, config, today, tz)?;

    // 4. Goals
    let goal_statuses = crate::core::goal::goal_status_in_tz(db, None, tz)?;
    let goals: Vec<GoalContext> = goal_statuses
        .into_iter()
        .filter(|g| type_filter.is_none() || type_filter.unwrap().contains(&g.metric_type.as_str()))
        .map(|g| {
            let summary = if g.is_met {
                format!(
                    "{} goal met ({} {})",
                    g.metric_type, g.direction, g.target_value
                )
            } else if let Some(current) = g.current_value {
                format!(
                    "{}: {:.1} / {:.1} ({})",
                    g.metric_type, current, g.target_value, g.direction
                )
            } else {
                format!("{} goal: no data yet", g.metric_type)
            };
            GoalContext {
                metric_type: g.metric_type,
                target: g.target_value,
                direction: g.direction,
                timeframe: g.timeframe,
                current: g.current_value,
                is_met: g.is_met,
                summary,
            }
        })
        .collect();

    // 5. Medications (+ due today + stock alerts)
    let mut alerts = Vec::new();
    let medications =
        match crate::core::med::adherence_status_for_date_in_tz(db, None, 7, today, tz) {
            Ok(med_statuses) if !med_statuses.is_empty() => {
                let active_count = med_statuses.len();
                let mut scheduled_ratios: Vec<f64> = Vec::new();
                let mut adherent_count = 0usize;

                for s in &med_statuses {
                    if let Some(adh) = s.adherent_today {
                        if adh {
                            adherent_count += 1;
                        }
                        let ratio = if let Some(req) = s.required_today {
                            if req > 0 {
                                f64::from(s.taken_today.min(req)) / f64::from(req)
                            } else {
                                1.0
                            }
                        } else if adh {
                            1.0
                        } else {
                            0.0
                        };
                        scheduled_ratios.push(ratio);
                    }
                }

                let total_scheduled = scheduled_ratios.len();
                let adherence_today = if total_scheduled > 0 {
                    scheduled_ratios.iter().sum::<f64>() / total_scheduled as f64
                } else {
                    1.0
                };

                let adherence_values: Vec<f64> =
                    med_statuses.iter().filter_map(|s| s.adherence_7d).collect();
                let adherence_7d = if adherence_values.is_empty() {
                    None
                } else {
                    Some(adherence_values.iter().sum::<f64>() / adherence_values.len() as f64)
                };

                for s in &med_statuses {
                    if s.low_stock
                        && let (Some(stock), Some(refill_at)) = (s.stock, s.refill_at)
                    {
                        alerts.push(AlertItem {
                            alert_type: "med_refill".to_string(),
                            message: format!(
                                "Low stock for {}: {} remaining (refill threshold: {})",
                                s.name, stock, refill_at
                            ),
                        });
                    }
                }

                let meds: Vec<MedBrief> = med_statuses
                    .iter()
                    .map(|s| MedBrief {
                        name: s.name.clone(),
                        adherent_today: s.adherent_today,
                        adherence_7d: s.adherence_7d,
                        streak: s.streak_days,
                        schedule: s.schedule.clone(),
                        timing: s.timing.clone(),
                        stock: s.stock,
                        refill_at: s.refill_at,
                        low_stock: s.low_stock,
                    })
                    .collect();

                let due = crate::core::med::due_medications_in_tz(db, today, tz)?;

                let summary = format!(
                    "{} active medication(s). {}/{} taken today.{}",
                    active_count,
                    adherent_count,
                    total_scheduled,
                    adherence_7d
                        .map(|a| format!(" {:.0}% adherence (7d).", a * 100.0))
                        .unwrap_or_default()
                );

                Some(MedicationContext {
                    active_count,
                    adherence_today,
                    adherence_7d,
                    medications: meds,
                    due,
                    summary,
                })
            }
            _ => None,
        };

    // 6. Recent notes (last `days` days, capped at 10 most recent, 280 chars/note, 3 KB total budget)
    let raw_notes = db.query_notes_in_tz(
        Some(start_date),
        Some(today),
        None,
        None,
        Some(CONTEXT_RECENT_NOTES_LIMIT),
        tz,
    )?;
    let (notes, notes_truncated) = apply_notes_budget(raw_notes);

    // 7. Streaks
    let streaks = status::compute_streaks_in_tz(db, today, tz)?;

    // 8. Pain & consecutive pain alerts
    let today_entries = db.query_by_date_in_tz(today, tz)?;
    let threshold = config.alerts.pain_threshold as f64;
    for entry in &today_entries {
        if (entry.metric_type == "pain" || entry.metric_type == "soreness")
            && entry.value >= threshold
        {
            alerts.push(AlertItem {
                alert_type: "pain_elevated".to_string(),
                message: format!(
                    "{} at {}/10, above threshold of {}",
                    entry.metric_type, entry.value, threshold
                ),
            });
        }
    }

    let consecutive = status::check_consecutive_pain_in_tz(db, today, &config.alerts, tz)?;
    for alert in &consecutive {
        alerts.push(AlertItem {
            alert_type: "consecutive_pain".to_string(),
            message: format!(
                "{} above threshold for {} consecutive days (latest: {})",
                alert.metric_type, alert.consecutive_days, alert.latest_value
            ),
        });
    }

    // 9. Anomalies
    let anomaly_result =
        anomaly::detect_for_date_in_tz(db, None, days.max(14), Threshold::Moderate, today, tz)?;
    let anomalies: Vec<Anomaly> = anomaly_result
        .anomalies
        .into_iter()
        .filter(|a| type_filter.is_none() || type_filter.unwrap().contains(&a.metric_type.as_str()))
        .collect();

    for a in &anomalies {
        alerts.push(AlertItem {
            alert_type: "anomaly".to_string(),
            message: a.summary.clone(),
        });
    }

    // 10. Top-level summary
    let summary = generate_top_summary(
        &metrics,
        &nutrition,
        &goals,
        &medications,
        &notes,
        &streaks,
        &anomalies,
    );

    Ok(ContextResult {
        generated_at: now.to_rfc3339(),
        timezone: tz.name(),
        period: ContextPeriod {
            start: start_date.to_string(),
            end: today.to_string(),
            days,
        },
        profile: config.profile.clone(),
        summary,
        metrics,
        nutrition,
        goals,
        medications,
        notes,
        notes_truncated,
        streaks,
        alerts,
        anomalies,
    })
}

fn truncate_excerpt(text: &str, max_chars: usize, max_bytes: usize) -> (String, bool) {
    if text.chars().count() <= max_chars && text.len() <= max_bytes {
        return (text.to_string(), false);
    }
    let ellipsis = "...";
    let char_budget = max_chars.saturating_sub(ellipsis.len());
    let byte_budget = max_bytes.saturating_sub(ellipsis.len());

    let mut out = String::new();
    for (idx, ch) in text.chars().enumerate() {
        if idx >= char_budget || out.len() + ch.len_utf8() > byte_budget {
            break;
        }
        out.push(ch);
    }
    out.push_str(ellipsis);
    (out, true)
}

fn apply_notes_budget(raw_notes: Vec<Note>) -> (Vec<ContextNote>, bool) {
    let mut out: Vec<ContextNote> = Vec::with_capacity(raw_notes.len());
    // Reserve 2 bytes for the JSON array brackets `[]`.
    let mut used_bytes = 2usize;
    let mut any_truncated = false;

    for n in raw_notes {
        let sep_bytes = if out.is_empty() { 0 } else { 1 };
        let remaining_bytes = CONTEXT_NOTES_MAX_BYTES.saturating_sub(used_bytes + sep_bytes);
        if remaining_bytes < 64 {
            any_truncated = true;
            break;
        }

        let mut note_truncated = false;
        let mut bounded_tags: Vec<String> = Vec::new();
        for (idx, tag) in n.tags.iter().enumerate() {
            if idx >= CONTEXT_NOTE_MAX_TAGS {
                note_truncated = true;
                break;
            }
            let (clipped_tag, was_clipped) = truncate_excerpt(
                tag,
                CONTEXT_NOTE_MAX_TAG_CHARS,
                CONTEXT_NOTE_MAX_TAG_CHARS * 4,
            );
            if was_clipped {
                note_truncated = true;
            }
            bounded_tags.push(clipped_tag);
        }

        let (excerpt, text_clipped) =
            truncate_excerpt(&n.text, CONTEXT_NOTE_MAX_CHARS, remaining_bytes);
        if text_clipped {
            note_truncated = true;
        }

        let mut candidate = ContextNote {
            id: n.id,
            timestamp: n.timestamp,
            category: n.category,
            text: excerpt,
            tags: bounded_tags,
            truncated: note_truncated,
        };

        let mut serialized_len = serde_json::to_string(&candidate)
            .map(|s| s.len())
            .unwrap_or(usize::MAX);

        // If full serialized JSON (including tags + escaping + keys) still exceeds remaining budget,
        // drop tags first, then progressively shrink `text` until it fits.
        if serialized_len > remaining_bytes && !candidate.tags.is_empty() {
            candidate.tags.clear();
            candidate.truncated = true;
            serialized_len = serde_json::to_string(&candidate)
                .map(|s| s.len())
                .unwrap_or(usize::MAX);
        }

        if serialized_len > remaining_bytes {
            candidate.truncated = true;
            let mut max_text_bytes =
                remaining_bytes.saturating_sub(serialized_len.saturating_sub(candidate.text.len()));
            while serialized_len > remaining_bytes && max_text_bytes >= 8 {
                let (shorter, _) =
                    truncate_excerpt(&n.text, CONTEXT_NOTE_MAX_CHARS, max_text_bytes);
                candidate.text = shorter;
                serialized_len = serde_json::to_string(&candidate)
                    .map(|s| s.len())
                    .unwrap_or(usize::MAX);
                max_text_bytes /= 2;
            }
        }

        if serialized_len > remaining_bytes {
            any_truncated = true;
            break;
        }

        if candidate.truncated {
            any_truncated = true;
        }
        used_bytes += sep_bytes + serialized_len;
        out.push(candidate);
    }

    (out, any_truncated)
}

fn compute_windowed_trend(entries: &[crate::models::metric::Metric], tz: &AppTz) -> TrendInfo {
    let mut day_data: BTreeMap<NaiveDate, (f64, u32)> = BTreeMap::new();
    for e in entries {
        let date = tz.date_of(e.timestamp);
        let entry = day_data.entry(date).or_insert((0.0, 0));
        entry.0 += e.value;
        entry.1 += 1;
    }
    let avgs: Vec<f64> = day_data
        .values()
        .map(|(sum, cnt)| sum / *cnt as f64)
        .collect();

    if avgs.len() < 2 {
        return TrendInfo {
            direction: "stable".to_string(),
            rate: 0.0,
            rate_unit: "per day".to_string(),
        };
    }

    let n = avgs.len() as f64;
    let xs: Vec<f64> = (0..avgs.len()).map(|i| i as f64).collect();
    let sum_x: f64 = xs.iter().sum();
    let sum_y: f64 = avgs.iter().sum();
    let sum_xy: f64 = xs.iter().zip(avgs.iter()).map(|(x, y)| x * y).sum();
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

    TrendInfo {
        direction: direction.to_string(),
        rate,
        rate_unit: "per day".to_string(),
    }
}

fn generate_metric_summary(
    metric_type: &str,
    latest: &Option<LatestValue>,
    trend: &Option<TrendInfo>,
    stats: &MetricStats,
) -> String {
    let mut parts = Vec::new();

    if let Some(l) = latest {
        parts.push(format!("{} at {:.1}", metric_type, l.value));
    }

    if let Some(t) = trend {
        if t.direction != "stable" {
            parts.push(format!(
                "{} {:.1} {}",
                t.direction,
                t.rate.abs(),
                t.rate_unit
            ));
        } else {
            parts.push("stable".to_string());
        }
    }

    if stats.count > 1 {
        parts.push(format!("{} readings", stats.count));
    }

    if parts.is_empty() {
        "no data".to_string()
    } else {
        parts.join(", ")
    }
}

fn generate_top_summary(
    metrics: &HashMap<String, MetricContext>,
    nutrition: &MealSummary,
    goals: &[GoalContext],
    medications: &Option<MedicationContext>,
    notes: &[ContextNote],
    streaks: &status::Streaks,
    anomalies: &[Anomaly],
) -> String {
    let mut parts = Vec::new();

    if !metrics.is_empty() {
        parts.push(format!("Tracking {} metric type(s).", metrics.len()));
    } else {
        parts.push("No metrics tracked in this period.".to_string());
    }

    if nutrition.meal_count > 0 || nutrition.effective_kcal > 0.0 {
        let mut s = format!(
            "Today: {} meal(s), {:.0} kcal, {:.0}g protein",
            nutrition.meal_count, nutrition.effective_kcal, nutrition.totals.protein_g
        );
        if let Some(rem) = nutrition.remaining.calorie_remaining_kcal {
            s.push_str(&format!(" ({:.0} kcal remaining)", rem));
        }
        s.push('.');
        parts.push(s);
    }

    if !goals.is_empty() {
        let met = goals.iter().filter(|g| g.is_met).count();
        parts.push(format!("{}/{} goal(s) met.", met, goals.len()));
    }

    if let Some(meds) = medications {
        parts.push(meds.summary.clone());
    }

    if !notes.is_empty() {
        parts.push(format!("{} recent note(s).", notes.len()));
    }

    if streaks.logging_days > 0 {
        parts.push(format!("Logging streak: {} day(s).", streaks.logging_days));
    }

    if !anomalies.is_empty() {
        parts.push(format!(
            "{} anomal{} detected.",
            anomalies.len(),
            if anomalies.len() == 1 { "y" } else { "ies" }
        ));
    }

    parts.join(" ")
}
