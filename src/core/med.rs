use anyhow::{Result, bail};
use chrono::{DateTime, Datelike, NaiveDate, Utc};
use serde::Serialize;
use uuid::Uuid;

use crate::core::tz::AppTz;
use crate::db::Database;
use crate::models::config::Config;
use crate::models::med::{Frequency, MedTiming, Medication, Route, parse_dose};
use crate::models::metric::{Category, Metric};

// ---------------------------------------------------------------------------
// Adherence & Due structs
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct MedStatus {
    pub name: String,
    pub dose: Option<String>,
    pub route: String,
    pub frequency: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub schedule: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timing: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stock: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refill_at: Option<i64>,
    pub low_stock: bool,
    pub required_today: Option<u32>,
    pub taken_today: u32,
    pub adherent_today: Option<bool>,
    pub streak_days: Option<u32>,
    pub adherence_7d: Option<f64>,
    pub adherence_30d: Option<f64>,
    pub adherence_history: Option<Vec<DayAdherence>>,
}

#[derive(Debug, Serialize)]
pub struct DayAdherence {
    pub date: NaiveDate,
    pub required: u32,
    pub taken: u32,
    pub adherent: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct DueMedication {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dose: Option<String>,
    pub route: String,
    pub frequency: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub schedule: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub due_slots: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timing: Option<String>,
    pub required_today: u32,
    pub taken_today: u32,
    pub remaining_doses: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stock: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refill_at: Option<i64>,
    pub low_stock: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

// ---------------------------------------------------------------------------
// Param structs
// ---------------------------------------------------------------------------

/// Parameters for adding a new medication (kept backward-compatible with v0.5.0 callers).
pub struct AddMedicationParams<'a> {
    pub name: &'a str,
    pub dose: Option<&'a str>,
    pub freq: &'a str,
    pub route: Option<&'a str>,
    pub note: Option<&'a str>,
    pub started: Option<NaiveDate>,
}

/// Extended options for v0.6.0 medication scheduling & stock tracking.
#[derive(Default)]
pub struct MedExtraOptions<'a> {
    pub schedule: Option<&'a str>,
    pub timing: Option<&'a str>,
    pub stock: Option<i64>,
    pub refill_at: Option<i64>,
}

/// Parameters for partially editing an existing active medication.
#[derive(Default)]
pub struct EditMedicationParams<'a> {
    pub dose: Option<&'a str>,
    pub freq: Option<&'a str>,
    pub route: Option<&'a str>,
    pub note: Option<&'a str>,
    pub schedule: Option<&'a str>,
    pub timing: Option<&'a str>,
    pub stock: Option<i64>,
    pub refill_at: Option<i64>,
}

fn parse_schedule(raw: Option<&str>) -> Vec<String> {
    raw.map(|s| {
        s.split(',')
            .map(|p| p.trim().to_lowercase())
            .filter(|p| !p.is_empty())
            .collect()
    })
    .unwrap_or_default()
}

fn validate_non_neg_count(name: &str, v: Option<i64>) -> Result<Option<i64>> {
    if let Some(n) = v
        && n < 0
    {
        bail!("{name} must be a non-negative integer");
    }
    Ok(v)
}

// ---------------------------------------------------------------------------
// add_medication
// ---------------------------------------------------------------------------

pub fn add_medication(
    db: &Database,
    config: &Config,
    params: AddMedicationParams<'_>,
) -> Result<Medication> {
    add_medication_with_options(db, config, params, MedExtraOptions::default())
}

pub fn add_medication_with_options(
    db: &Database,
    config: &Config,
    params: AddMedicationParams<'_>,
    extra: MedExtraOptions<'_>,
) -> Result<Medication> {
    let tz = config.resolve_tz()?;
    let frequency: Frequency = params.freq.parse()?;
    let route_parsed: Route = params
        .route
        .unwrap_or("oral")
        .parse()
        .unwrap_or(Route::Oral);
    let parsed = parse_dose(params.dose);
    let timing: Option<MedTiming> = match extra.timing {
        Some(t) if !t.trim().is_empty() => Some(t.parse()?),
        _ => None,
    };
    let schedule = parse_schedule(extra.schedule);
    let stock = validate_non_neg_count("--stock", extra.stock)?;
    let refill_at = validate_non_neg_count("--refill-at", extra.refill_at)?;

    let mut med = Medication::new(params.name, frequency);
    med.route = route_parsed;
    med.schedule = schedule;
    med.timing = timing;
    med.stock = stock;
    med.refill_at = refill_at;

    if let Some(d) = params.dose {
        med.dose = Some(d.to_string());
    }
    med.dose_value = parsed.value;
    med.dose_unit = Some(parsed.unit);

    if let Some(n) = params.note {
        med.note = Some(n.to_string());
    }

    if let Some(d) = params.started {
        med.started_at = tz.local_date_to_utc_noon(d);
    }

    match db.insert_medication(&med) {
        Ok(()) => Ok(med),
        Err(e) => {
            let msg = e.to_string();
            if msg.contains("UNIQUE") || msg.contains("unique") || msg.contains("constraint") {
                bail!(
                    "Medication '{}' is already active. Use `med stop` first, then `med add` to restart with new settings.",
                    params.name
                );
            }
            Err(e)
        }
    }
}

// ---------------------------------------------------------------------------
// edit_medication
// ---------------------------------------------------------------------------

pub fn edit_medication(
    db: &Database,
    config: &Config,
    name: &str,
    params: EditMedicationParams<'_>,
) -> Result<Medication> {
    let resolved = config.resolve_alias(name);
    let mut med = db
        .get_medication_by_name(&resolved)?
        .ok_or_else(|| anyhow::anyhow!("Active medication '{}' not found.", resolved))?;

    if let Some(d) = params.dose {
        let parsed = parse_dose(Some(d));
        med.dose = if d.is_empty() {
            None
        } else {
            Some(d.to_string())
        };
        med.dose_value = parsed.value;
        med.dose_unit = Some(parsed.unit);
    }
    if let Some(f) = params.freq {
        med.frequency = f.parse()?;
    }
    if let Some(r) = params.route {
        med.route = r.parse().unwrap_or(Route::Oral);
    }
    if let Some(n) = params.note {
        med.note = if n.is_empty() {
            None
        } else {
            Some(n.to_string())
        };
    }
    if let Some(s) = params.schedule {
        med.schedule = parse_schedule(Some(s));
    }
    if let Some(t) = params.timing {
        med.timing = if t.trim().is_empty() {
            None
        } else {
            Some(t.parse()?)
        };
    }
    if let Some(st) = validate_non_neg_count("--stock", params.stock)? {
        med.stock = Some(st);
    }
    if let Some(ra) = validate_non_neg_count("--refill-at", params.refill_at)? {
        med.refill_at = Some(ra);
    }

    db.update_medication(&med)?;
    Ok(med)
}

// ---------------------------------------------------------------------------
// take_medication
// ---------------------------------------------------------------------------

pub fn take_medication(
    db: &Database,
    config: &Config,
    name: &str,
    dose_override: Option<&str>,
    note: Option<&str>,
    tags: Option<&str>,
    date: Option<NaiveDate>,
) -> Result<(Metric, Medication)> {
    let tz = config.resolve_tz()?;
    let ts = date.map(|d| tz.local_date_to_utc_noon(d));
    take_medication_with_timestamp(db, config, name, dose_override, note, tags, ts)
}

pub fn take_medication_with_timestamp(
    db: &Database,
    config: &Config,
    name: &str,
    dose_override: Option<&str>,
    note: Option<&str>,
    tags: Option<&str>,
    timestamp_override: Option<DateTime<Utc>>,
) -> Result<(Metric, Medication)> {
    let resolved = config.resolve_alias(name);

    // Look up medication: active first, then any
    let mut medication = match db.get_medication_by_name(&resolved)? {
        Some(m) => m,
        None => match db.get_medication_by_name_any(&resolved)? {
            Some(m) => m,
            None => bail!("Medication '{}' not found. Use `med add` first.", resolved),
        },
    };

    let is_stopped = !medication.active;

    // Build note
    let dose_note = if let Some(ov) = dose_override {
        Some(format!("{ov} (override)"))
    } else {
        medication.dose.clone()
    };

    let final_note = match (dose_note, is_stopped, note) {
        (Some(dn), true, Some(n)) => Some(format!("{dn} (stopped); {n}")),
        (Some(dn), true, None) => Some(format!("{dn} (stopped)")),
        (Some(dn), false, Some(n)) => Some(format!("{dn}; {n}")),
        (Some(dn), false, None) => Some(dn),
        (None, true, Some(n)) => Some(format!("(stopped); {n}")),
        (None, true, None) => Some("(stopped)".to_string()),
        (None, false, Some(n)) => Some(n.to_string()),
        (None, false, None) => None,
    };

    let timestamp = timestamp_override.unwrap_or_else(Utc::now);

    // Build tags
    let parsed_tags: Vec<String> = tags
        .map(|t| {
            t.split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();

    // Build metric struct directly (NOT Metric::new) to set category correctly
    let metric = Metric {
        id: Uuid::new_v4().to_string(),
        timestamp,
        category: Category::Medication,
        metric_type: resolved,
        value: 1.0,
        unit: "dose".to_string(),
        note: final_note,
        tags: parsed_tags,
        source: "med_take".to_string(),
    };

    db.insert_metric(&metric)?;

    // Decrement stock if tracked (clamped at 0)
    if let Some(current_stock) = medication.stock {
        let new_stock = (current_stock - 1).max(0);
        db.update_medication_stock(&medication.id, new_stock)?;
        medication.stock = Some(new_stock);
    }

    Ok((metric, medication))
}

// ---------------------------------------------------------------------------
// stop_medication / remove_medication / list_medications
// ---------------------------------------------------------------------------

pub fn stop_medication(
    db: &Database,
    name: &str,
    reason: Option<&str>,
    date: Option<NaiveDate>,
) -> Result<bool> {
    let tz = AppTz::system_local();
    stop_medication_in_tz(db, name, reason, date, &tz)
}

pub fn stop_medication_in_tz(
    db: &Database,
    name: &str,
    reason: Option<&str>,
    date: Option<NaiveDate>,
    tz: &AppTz,
) -> Result<bool> {
    let stopped_at = date
        .map(|d| tz.local_date_to_utc_noon(d))
        .unwrap_or_else(Utc::now);

    db.stop_medication(name, stopped_at, reason)
}

pub fn remove_medication(db: &Database, name: &str) -> Result<bool> {
    db.remove_medication(name)
}

pub fn list_medications(db: &Database, include_stopped: bool) -> Result<Vec<Medication>> {
    db.list_medications(include_stopped)
}

// ---------------------------------------------------------------------------
// due_medications
// ---------------------------------------------------------------------------

/// Compute medications / scheduled doses due on `date` (defaulting to today in `tz`)
/// that have not yet been completely taken.
pub fn due_medications(
    db: &Database,
    config: &Config,
    date: Option<NaiveDate>,
) -> Result<(NaiveDate, Vec<DueMedication>)> {
    let tz = config.resolve_tz()?;
    let target_date = date.unwrap_or_else(|| tz.today());
    let due = due_medications_in_tz(db, target_date, &tz)?;
    Ok((target_date, due))
}

pub fn due_medications_in_tz(
    db: &Database,
    date: NaiveDate,
    tz: &AppTz,
) -> Result<Vec<DueMedication>> {
    let meds = db.list_medications(false)?;
    if meds.is_empty() {
        return Ok(Vec::new());
    }

    let day_entries = db.query_by_date_in_tz(date, tz)?;
    let mut due = Vec::new();

    for med in &meds {
        if med.frequency == Frequency::AsNeeded {
            continue;
        }
        let started_date = tz.date_of(med.started_at);
        if date < started_date {
            continue;
        }
        if let Some(stopped) = med.stopped_at
            && date > tz.date_of(stopped)
        {
            continue;
        }

        if med.frequency == Frequency::Weekly {
            let weekday = date.weekday().num_days_from_monday();
            let week_start = date - chrono::Duration::days(weekday as i64);
            let week_entries = db.query_by_date_range_in_tz(week_start, date, tz)?;
            let taken_week = week_entries
                .iter()
                .filter(|m| m.metric_type == med.name && m.source == "med_take")
                .count() as u32;
            if taken_week < 1 {
                due.push(DueMedication {
                    name: med.name.clone(),
                    dose: med.dose.clone(),
                    route: med.route.to_string(),
                    frequency: med.frequency.to_string(),
                    schedule: med.schedule.clone(),
                    due_slots: med.schedule.clone(),
                    timing: med.timing.map(|t| t.to_string()),
                    required_today: 1,
                    taken_today: taken_week,
                    remaining_doses: 1,
                    stock: med.stock,
                    refill_at: med.refill_at,
                    low_stock: med.is_low_stock(),
                    note: med.note.clone(),
                });
            }
            continue;
        }

        let required_today = if !med.schedule.is_empty() {
            (med.schedule.len() as u32).max(med.frequency.required_per_day().unwrap_or(1))
        } else {
            med.frequency.required_per_day().unwrap_or(1)
        };

        let med_takes: Vec<&Metric> = day_entries
            .iter()
            .filter(|m| m.metric_type == med.name && m.source == "med_take")
            .collect();
        let taken_today = med_takes.len() as u32;

        if taken_today >= required_today {
            continue;
        }

        // Compute remaining schedule slots: match tagged slots first, then consume remaining in order.
        let due_slots = if !med.schedule.is_empty() {
            let mut remaining_slots = med.schedule.clone();
            let mut untagged_takes = 0usize;
            for take in &med_takes {
                let mut matched = false;
                for tag in &take.tags {
                    let t_lower = tag.to_lowercase();
                    if let Some(pos) = remaining_slots.iter().position(|s| s == &t_lower) {
                        remaining_slots.remove(pos);
                        matched = true;
                        break;
                    }
                }
                if !matched {
                    untagged_takes += 1;
                }
            }
            let drop_n = untagged_takes.min(remaining_slots.len());
            remaining_slots.drain(0..drop_n);
            remaining_slots
        } else {
            Vec::new()
        };

        due.push(DueMedication {
            name: med.name.clone(),
            dose: med.dose.clone(),
            route: med.route.to_string(),
            frequency: med.frequency.to_string(),
            schedule: med.schedule.clone(),
            due_slots,
            timing: med.timing.map(|t| t.to_string()),
            required_today,
            taken_today,
            remaining_doses: required_today - taken_today,
            stock: med.stock,
            refill_at: med.refill_at,
            low_stock: med.is_low_stock(),
            note: med.note.clone(),
        });
    }

    Ok(due)
}

// ---------------------------------------------------------------------------
// adherence_status
// ---------------------------------------------------------------------------

pub fn adherence_status(
    db: &Database,
    name: Option<&str>,
    last_days: u32,
) -> Result<Vec<MedStatus>> {
    let tz = AppTz::system_local();
    adherence_status_in_tz(db, name, last_days, &tz)
}

pub fn adherence_status_in_tz(
    db: &Database,
    name: Option<&str>,
    last_days: u32,
    tz: &AppTz,
) -> Result<Vec<MedStatus>> {
    let meds = if let Some(n) = name {
        match db.get_medication_by_name(n)? {
            Some(m) => vec![m],
            None => match db.get_medication_by_name_any(n)? {
                Some(m) => vec![m],
                None => bail!("Medication '{}' not found.", n),
            },
        }
    } else {
        db.list_medications(false)?
    };

    let single_med = name.is_some();
    let today = tz.today();
    let today_entries = db.query_by_date_in_tz(today, tz)?;

    let mut results = Vec::new();
    for med in &meds {
        let required_per_day = med.frequency.required_per_day();
        let is_as_needed = med.frequency == Frequency::AsNeeded;
        let is_weekly = med.frequency == Frequency::Weekly;

        let taken_today = today_entries
            .iter()
            .filter(|m| m.metric_type == med.name && m.source == "med_take")
            .count() as u32;

        let required_today = if is_weekly || is_as_needed {
            None
        } else {
            required_per_day
        };

        let adherent_today = if is_as_needed {
            None
        } else if is_weekly {
            let weekday = today.weekday().num_days_from_monday();
            let week_start = today - chrono::Duration::days(weekday as i64);
            let week_entries = db.query_by_date_range_in_tz(week_start, today, tz)?;
            let taken_this_week = week_entries
                .iter()
                .filter(|m| m.metric_type == med.name && m.source == "med_take")
                .count();
            Some(taken_this_week >= 1)
        } else {
            Some(taken_today >= required_per_day.unwrap_or(0))
        };

        let (streak_days, adherence_7d, adherence_30d, adherence_history) = if is_as_needed {
            (None, None, None, None)
        } else {
            let started_date = tz.date_of(med.started_at);
            let stopped_date = med.stopped_at.map(|t| tz.date_of(t));

            let mut streak = 0u32;
            if is_weekly {
                let weekday = today.weekday().num_days_from_monday();
                let mut week_start = today - chrono::Duration::days(weekday as i64);
                loop {
                    if week_start < started_date - chrono::Duration::days(6) {
                        break;
                    }
                    if let Some(sd) = stopped_date
                        && week_start > sd
                    {
                        break;
                    }
                    let week_end = week_start + chrono::Duration::days(6);
                    let entries = db.query_by_date_range_in_tz(week_start, week_end, tz)?;
                    let taken = entries
                        .iter()
                        .filter(|m| m.metric_type == med.name && m.source == "med_take")
                        .count();
                    if taken >= 1 {
                        streak += 1;
                    } else {
                        break;
                    }
                    week_start -= chrono::Duration::days(7);
                }
            } else {
                for i in 0.. {
                    let day = today - chrono::Duration::days(i);
                    if day < started_date {
                        break;
                    }
                    if let Some(sd) = stopped_date
                        && day > sd
                    {
                        break;
                    }
                    let day_adherent = check_day_adherent(db, &med.name, day, &med.frequency, tz)?;
                    if day_adherent {
                        streak += 1;
                    } else {
                        break;
                    }
                }
            }

            let adh_7d = compute_adherence_window(
                db,
                &med.name,
                &med.frequency,
                today,
                7,
                started_date,
                stopped_date,
                tz,
            )?;

            let adh_30d = if single_med {
                compute_adherence_window(
                    db,
                    &med.name,
                    &med.frequency,
                    today,
                    30,
                    started_date,
                    stopped_date,
                    tz,
                )?
            } else {
                None
            };

            let history = if single_med {
                let mut days = Vec::new();
                if is_weekly {
                    let weekday = today.weekday().num_days_from_monday();
                    let current_week_start = today - chrono::Duration::days(weekday as i64);
                    let weeks = last_days.div_ceil(7);
                    for i in 0..weeks {
                        let ws = current_week_start - chrono::Duration::days(i as i64 * 7);
                        let we = ws + chrono::Duration::days(6);
                        if we < started_date {
                            break;
                        }
                        if let Some(sd) = stopped_date
                            && ws > sd
                        {
                            continue;
                        }
                        let entries = db.query_by_date_range_in_tz(ws, we, tz)?;
                        let taken = entries
                            .iter()
                            .filter(|m| m.metric_type == med.name && m.source == "med_take")
                            .count() as u32;
                        days.push(DayAdherence {
                            date: ws,
                            required: 1,
                            taken,
                            adherent: taken >= 1,
                        });
                    }
                } else {
                    for i in 0..last_days {
                        let day = today - chrono::Duration::days(i as i64);
                        if day < started_date {
                            break;
                        }
                        if let Some(sd) = stopped_date
                            && day > sd
                        {
                            continue;
                        }
                        let required = day_required(&med.frequency);
                        let day_entries = db.query_by_date_in_tz(day, tz)?;
                        let taken = day_entries
                            .iter()
                            .filter(|m| m.metric_type == med.name && m.source == "med_take")
                            .count() as u32;
                        let adherent = taken >= required;
                        days.push(DayAdherence {
                            date: day,
                            required,
                            taken,
                            adherent,
                        });
                    }
                }
                Some(days)
            } else {
                None
            };

            (Some(streak), adh_7d, adh_30d, history)
        };

        results.push(MedStatus {
            name: med.name.clone(),
            dose: med.dose.clone(),
            route: med.route.to_string(),
            frequency: med.frequency.to_string(),
            schedule: med.schedule.clone(),
            timing: med.timing.map(|t| t.to_string()),
            stock: med.stock,
            refill_at: med.refill_at,
            low_stock: med.is_low_stock(),
            required_today,
            taken_today,
            adherent_today,
            streak_days,
            adherence_7d,
            adherence_30d,
            adherence_history,
        });
    }

    Ok(results)
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn check_day_adherent(
    db: &Database,
    med_name: &str,
    day: NaiveDate,
    frequency: &Frequency,
    tz: &AppTz,
) -> Result<bool> {
    let required = frequency.required_per_day().unwrap_or(1);
    let entries = db.query_by_date_in_tz(day, tz)?;
    let taken = entries
        .iter()
        .filter(|m| m.metric_type == med_name && m.source == "med_take")
        .count() as u32;
    Ok(taken >= required)
}

fn check_week_adherent(
    db: &Database,
    med_name: &str,
    week_start: NaiveDate,
    week_end: NaiveDate,
    tz: &AppTz,
) -> Result<bool> {
    let entries = db.query_by_date_range_in_tz(week_start, week_end, tz)?;
    let taken = entries
        .iter()
        .filter(|m| m.metric_type == med_name && m.source == "med_take")
        .count();
    Ok(taken >= 1)
}

fn day_required(frequency: &Frequency) -> u32 {
    frequency.required_per_day().unwrap_or(1)
}

#[allow(clippy::too_many_arguments)]
fn compute_adherence_window(
    db: &Database,
    med_name: &str,
    frequency: &Frequency,
    today: NaiveDate,
    window: u32,
    started_date: NaiveDate,
    stopped_date: Option<NaiveDate>,
    tz: &AppTz,
) -> Result<Option<f64>> {
    let mut eligible = 0u32;
    let mut adherent_count = 0u32;

    if *frequency == Frequency::Weekly {
        let weekday = today.weekday().num_days_from_monday();
        let current_week_start = today - chrono::Duration::days(weekday as i64);
        let weeks = window.div_ceil(7);
        for i in 0..weeks {
            let week_start = current_week_start - chrono::Duration::days(i as i64 * 7);
            let week_end = week_start + chrono::Duration::days(6);
            if week_end < started_date {
                continue;
            }
            if let Some(sd) = stopped_date
                && week_start > sd
            {
                continue;
            }
            eligible += 1;
            if check_week_adherent(db, med_name, week_start, week_end, tz)? {
                adherent_count += 1;
            }
        }

        return if eligible == 0 {
            Ok(None)
        } else {
            Ok(Some(f64::from(adherent_count) / f64::from(eligible)))
        };
    }

    for i in 0..window {
        let day = today - chrono::Duration::days(i as i64);
        if day < started_date {
            continue;
        }
        if let Some(sd) = stopped_date
            && day > sd
        {
            continue;
        }
        eligible += 1;
        if check_day_adherent(db, med_name, day, frequency, tz)? {
            adherent_count += 1;
        }
    }

    if eligible == 0 {
        Ok(None)
    } else {
        Ok(Some(f64::from(adherent_count) / f64::from(eligible)))
    }
}
