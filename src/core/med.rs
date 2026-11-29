use anyhow::{Result, bail};
use chrono::{DateTime, Datelike, NaiveDate, Utc};
use serde::Serialize;
use uuid::Uuid;

use crate::core::tz::{
    AppTz, MAX_LOOKBACK_DAYS, checked_add_days_i64, checked_sub_days, validate_supported_date,
};
use crate::db::Database;
use crate::db::meds::MedicationPatch;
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

/// Shared single-source-of-truth evaluation of a medication's daily schedule/doses.
#[derive(Debug, Clone)]
pub struct DayScheduleEval {
    pub required: u32,
    pub taken_total: u32,
    pub effective_taken: u32,
    pub due_slots: Vec<String>,
    pub remaining_doses: u32,
    pub adherent: bool,
}

impl DayScheduleEval {
    pub fn adherence_ratio(&self) -> f64 {
        if self.required == 0 {
            1.0
        } else {
            f64::from(self.effective_taken.min(self.required)) / f64::from(self.required)
        }
    }
}

/// Effective daily dose requirement shared across `med due`, `med status`, and `context`.
///
/// Precedence: when `med.schedule` is non-empty for a daily-scheduled medication,
/// `required = max(schedule.len(), frequency.required_per_day())`.
/// Returns `None` for `Weekly` and `AsNeeded`.
pub fn effective_required_per_day(med: &Medication) -> Option<u32> {
    let freq_req = med.frequency.required_per_day()?;
    if !med.schedule.is_empty() {
        Some((med.schedule.len() as u32).max(freq_req))
    } else {
        Some(freq_req)
    }
}

/// Shared date-scoped course eligibility predicate across `med due`, `med status`, and `context`.
///
/// Policy: inclusive start date (`started_date <= query_date`), exclusive stop date
/// (`stopped_date.is_none() || query_date < stopped_date`).
pub fn is_med_eligible_on_date(med: &Medication, query_date: NaiveDate, tz: &AppTz) -> bool {
    let started_date = tz.date_of(med.started_at);
    if query_date < started_date {
        return false;
    }
    if let Some(stopped) = med.stopped_at {
        let stopped_date = tz.date_of(stopped);
        if query_date >= stopped_date {
            return false;
        }
    }
    true
}

/// Determine whether a logged metric dose belongs to a specific medication course,
/// preventing doses from a prior stopped course from satisfying a restarted course.
pub fn dose_belongs_to_course(
    med: &Medication,
    m: &Metric,
    all_courses: &[Medication],
    tz: &AppTz,
) -> bool {
    if m.metric_type != med.name || m.category != Category::Medication || m.source != "med_take" {
        return false;
    }
    if tz.date_of(m.timestamp) < tz.date_of(med.started_at) {
        return false;
    }
    if let Some(stop_ts) = med.stopped_at
        && m.timestamp > stop_ts
    {
        return false;
    }
    // Exclude doses that occurred at or before any prior stopped course's stop timestamp.
    for other in all_courses {
        if other.id != med.id
            && other.name == med.name
            && other.created_at <= med.created_at
            && let Some(prev_stop) = other.stopped_at
            && m.timestamp <= prev_stop
        {
            return false;
        }
    }
    true
}

/// Evaluate a day's doses against a medication's schedule & daily requirement.
///
/// Rules:
/// - Explicitly slot-tagged doses (any tag matching a slot in `med.schedule`, case-insensitive)
///   satisfy that slot **at most once**. Duplicate doses for an already-satisfied slot do NOT
///   clear other open slots.
/// - Only genuinely untagged doses (`tags.is_empty()`) fall back to open scheduled slots.
pub fn evaluate_day_schedule(med: &Medication, takes: &[&Metric]) -> DayScheduleEval {
    let required = effective_required_per_day(med).unwrap_or(1);
    let taken_total = takes.len() as u32;

    if med.schedule.is_empty() {
        let remaining_doses = required.saturating_sub(taken_total);
        return DayScheduleEval {
            required,
            taken_total,
            effective_taken: taken_total,
            due_slots: Vec::new(),
            remaining_doses,
            adherent: remaining_doses == 0,
        };
    }

    let mut remaining_slots = med.schedule.clone();
    let mut satisfied_slots = 0u32;
    let mut untagged_takes = 0u32;

    for take in takes {
        let matching_slot_tags: Vec<String> = take
            .tags
            .iter()
            .map(|t| t.trim().to_lowercase())
            .filter(|t| med.schedule.iter().any(|s| s == t))
            .collect();

        if !matching_slot_tags.is_empty() {
            // Explicitly tagged with one or more scheduled slot names: satisfy at most one open slot.
            for slot_tag in matching_slot_tags {
                if let Some(pos) = remaining_slots.iter().position(|s| s == &slot_tag) {
                    remaining_slots.remove(pos);
                    satisfied_slots += 1;
                    break;
                }
            }
        } else if take.tags.is_empty() {
            // Only genuinely untagged doses fall back to remaining open slots.
            untagged_takes += 1;
        }
    }

    let drop_n = (untagged_takes as usize).min(remaining_slots.len());
    remaining_slots.drain(0..drop_n);
    satisfied_slots += drop_n as u32;
    let extra_untagged = untagged_takes - drop_n as u32;
    let effective_taken = satisfied_slots + extra_untagged;

    let remaining_doses =
        (remaining_slots.len() as u32).max(required.saturating_sub(effective_taken));

    DayScheduleEval {
        required,
        taken_total,
        effective_taken,
        due_slots: remaining_slots,
        remaining_doses,
        adherent: remaining_doses == 0,
    }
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
        validate_supported_date(d)?;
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
    let mut patch = MedicationPatch::default();

    if let Some(d) = params.dose {
        let parsed = parse_dose(Some(d));
        patch.dose = Some(if d.is_empty() {
            None
        } else {
            Some(d.to_string())
        });
        patch.dose_value = Some(parsed.value);
        patch.dose_unit = Some(Some(parsed.unit));
    }
    if let Some(f) = params.freq {
        patch.frequency = Some(f.parse()?);
    }
    if let Some(r) = params.route {
        patch.route = Some(r.parse().unwrap_or(Route::Oral));
    }
    if let Some(n) = params.note {
        patch.note = Some(if n.is_empty() {
            None
        } else {
            Some(n.to_string())
        });
    }
    if let Some(s) = params.schedule {
        patch.schedule = Some(parse_schedule(Some(s)));
    }
    if let Some(t) = params.timing {
        patch.timing = Some(if t.trim().is_empty() {
            None
        } else {
            Some(t.parse()?)
        });
    }
    if let Some(st) = validate_non_neg_count("--stock", params.stock)? {
        patch.stock = Some(st);
    }
    if let Some(ra) = validate_non_neg_count("--refill-at", params.refill_at)? {
        patch.refill_at = Some(ra);
    }

    db.patch_active_medication_atomic(&resolved, &patch)?
        .ok_or_else(|| anyhow::anyhow!("Active medication '{}' not found.", resolved))
}

/// Resolve which medication course a dose at `timestamp` should debit.
///
/// - When `timestamp_override` is `Some(ts)`, selects the course covering `ts` so backdated
///   doses debit the course that was active at that time (failing cleanly if no course was active,
///   except when there is a single never-stopped course created with an implicit default start time).
/// - When `timestamp_override` is `None` (live take), prefers the active course and falls back
///   to the most recent stopped course (with `(stopped)` warning).
fn resolve_course_for_take(
    all_courses: &[Medication],
    name: &str,
    timestamp: DateTime<Utc>,
    timestamp_override: Option<DateTime<Utc>>,
    tz: &AppTz,
) -> Result<Medication> {
    if all_courses.is_empty() {
        bail!("Medication '{}' not found. Use `med add` first.", name);
    }

    if let Some(ts) = timestamp_override {
        let dose_date = tz.date_of(ts);
        let mut covering: Vec<&Medication> = all_courses
            .iter()
            .filter(|c| {
                let start_date = tz.date_of(c.started_at);
                if dose_date < start_date {
                    return false;
                }
                if let Some(stop_ts) = c.stopped_at {
                    let stop_date = tz.date_of(stop_ts);
                    if dose_date > stop_date {
                        return false;
                    }
                    if dose_date == stop_date && ts > stop_ts {
                        return false;
                    }
                }
                // Exclude courses whose predecessor stopped after `ts`.
                for other in all_courses {
                    if other.id != c.id
                        && other.created_at <= c.created_at
                        && let Some(prev_stop) = other.stopped_at
                        && ts <= prev_stop
                    {
                        return false;
                    }
                }
                true
            })
            .collect();

        if !covering.is_empty() {
            // Prefer the most recently started/created covering course.
            covering.sort_by_key(|c| (c.started_at, c.created_at));
            return Ok((*covering.last().unwrap()).clone());
        }

        // Back-compat fallback ONLY for a single active course with implicit default start time
        // (i.e. never stopped and `--started` was not explicitly specified).
        if all_courses.len() == 1
            && all_courses[0].active
            && all_courses[0].started_at == all_courses[0].created_at
        {
            return Ok(all_courses[0].clone());
        }

        bail!(
            "No medication course for '{}' was active at {}.",
            name,
            tz.date_of(ts)
        );
    }

    // Live take: prefer active course, else most recently created stopped course.
    if let Some(active) = all_courses.iter().find(|c| c.active) {
        return Ok(active.clone());
    }
    let latest_stopped = all_courses
        .iter()
        .max_by_key(|c| c.created_at)
        .expect("non-empty courses");
    let _ = timestamp;
    Ok(latest_stopped.clone())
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
    let ts = match date {
        Some(d) => {
            validate_supported_date(d)?;
            Some(tz.local_date_to_utc_noon(d))
        }
        None => None,
    };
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
    let tz = config.resolve_tz()?;
    let resolved = config.resolve_alias(name);
    let timestamp = timestamp_override.unwrap_or_else(Utc::now);

    let all_courses = db.list_medications_by_name(&resolved)?;
    let mut medication =
        resolve_course_for_take(&all_courses, &resolved, timestamp, timestamp_override, &tz)?;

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

    // Execute dose insert + atomic relative stock decrement inside one SQLite transaction.
    let committed_stock = db.record_med_take_atomic(&metric, &medication.id)?;
    medication.stock = committed_stock;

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
    let stopped_at = match date {
        Some(d) => {
            validate_supported_date(d)?;
            tz.local_date_to_utc_noon(d)
        }
        None => Utc::now(),
    };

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
    validate_supported_date(target_date)?;
    let due = due_medications_in_tz(db, target_date, &tz)?;
    Ok((target_date, due))
}

pub fn due_medications_in_tz(
    db: &Database,
    date: NaiveDate,
    tz: &AppTz,
) -> Result<Vec<DueMedication>> {
    validate_supported_date(date)?;
    // Load all courses (including stopped) so date-scoped historical queries evaluate
    // medications that were active on `date`.
    let all_meds = db.list_medications(true)?;
    if all_meds.is_empty() {
        return Ok(Vec::new());
    }

    let day_entries = db.query_by_date_in_tz(date, tz)?;
    let mut due = Vec::new();

    for med in &all_meds {
        if med.frequency == Frequency::AsNeeded {
            continue;
        }
        if !is_med_eligible_on_date(med, date, tz) {
            continue;
        }

        if med.frequency == Frequency::Weekly {
            let weekday = date.weekday().num_days_from_monday();
            let week_start = checked_sub_days(date, weekday, "week")?;
            let week_entries = db.query_by_date_range_in_tz(week_start, date, tz)?;
            let taken_week = week_entries
                .iter()
                .filter(|m| dose_belongs_to_course(med, m, &all_meds, tz))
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

        let med_takes: Vec<&Metric> = day_entries
            .iter()
            .filter(|m| dose_belongs_to_course(med, m, &all_meds, tz))
            .collect();
        let eval = evaluate_day_schedule(med, &med_takes);

        if eval.adherent {
            continue;
        }

        due.push(DueMedication {
            name: med.name.clone(),
            dose: med.dose.clone(),
            route: med.route.to_string(),
            frequency: med.frequency.to_string(),
            schedule: med.schedule.clone(),
            due_slots: eval.due_slots,
            timing: med.timing.map(|t| t.to_string()),
            required_today: eval.required,
            taken_today: eval.effective_taken,
            remaining_doses: eval.remaining_doses,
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
    adherence_status_for_date_in_tz(db, name, last_days, tz.today(), tz)
}

pub fn adherence_status_for_date_in_tz(
    db: &Database,
    name: Option<&str>,
    last_days: u32,
    today: NaiveDate,
    tz: &AppTz,
) -> Result<Vec<MedStatus>> {
    validate_supported_date(today)?;
    if last_days > MAX_LOOKBACK_DAYS {
        bail!(
            "--last value {} is out of range (maximum supported: {} days)",
            last_days,
            MAX_LOOKBACK_DAYS
        );
    }

    let all_courses = db.list_medications(true)?;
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
    let today_entries = db.query_by_date_in_tz(today, tz)?;

    let mut results = Vec::new();
    for med in &meds {
        let is_as_needed = med.frequency == Frequency::AsNeeded;
        let is_weekly = med.frequency == Frequency::Weekly;
        let eligible_today = is_med_eligible_on_date(med, today, tz);

        let today_takes: Vec<&Metric> = today_entries
            .iter()
            .filter(|m| dose_belongs_to_course(med, m, &all_courses, tz))
            .collect();

        let (required_today, taken_today, adherent_today) = if is_as_needed {
            (None, today_takes.len() as u32, None)
        } else if !eligible_today {
            // Future-start or already-stopped medication is NOT eligible/missed today.
            (None, 0, None)
        } else if is_weekly {
            let weekday = today.weekday().num_days_from_monday();
            let week_start = checked_sub_days(today, weekday, "week")?;
            let week_entries = db.query_by_date_range_in_tz(week_start, today, tz)?;
            let taken_this_week = week_entries
                .iter()
                .filter(|m| dose_belongs_to_course(med, m, &all_courses, tz))
                .count() as u32;
            (None, today_takes.len() as u32, Some(taken_this_week >= 1))
        } else {
            let eval = evaluate_day_schedule(med, &today_takes);
            (
                Some(eval.required),
                eval.effective_taken,
                Some(eval.adherent),
            )
        };

        let (streak_days, adherence_7d, adherence_30d, adherence_history) = if is_as_needed {
            (None, None, None, None)
        } else {
            let started_date = tz.date_of(med.started_at);
            let stopped_date = med.stopped_at.map(|t| tz.date_of(t));

            let mut streak = 0u32;
            if is_weekly {
                let weekday = today.weekday().num_days_from_monday();
                let mut week_start = checked_sub_days(today, weekday, "week")?;
                loop {
                    let week_end = checked_add_days_i64(week_start, 6)?;
                    if !week_has_eligible_day(week_start, week_end, started_date, stopped_date) {
                        break;
                    }
                    let entries = db.query_by_date_range_in_tz(week_start, week_end, tz)?;
                    let taken = entries
                        .iter()
                        .filter(|m| dose_belongs_to_course(med, m, &all_courses, tz))
                        .count();
                    if taken >= 1 {
                        streak += 1;
                    } else {
                        break;
                    }
                    match checked_add_days_i64(week_start, -7) {
                        Ok(prev) => week_start = prev,
                        Err(_) => break,
                    }
                }
            } else {
                for i in 0..=MAX_LOOKBACK_DAYS {
                    let Ok(day) = checked_sub_days(today, i, "streak") else {
                        break;
                    };
                    if day < started_date {
                        break;
                    }
                    if !is_med_eligible_on_date(med, day, tz) {
                        break;
                    }
                    let eval = eval_day_for_med(db, med, &all_courses, day, tz)?;
                    if eval.adherent {
                        streak += 1;
                    } else {
                        break;
                    }
                }
            }

            let adh_7d = compute_adherence_window(db, med, &all_courses, today, 7, tz)?;

            let adh_30d = if single_med {
                compute_adherence_window(db, med, &all_courses, today, 30, tz)?
            } else {
                None
            };

            let history = if single_med {
                let mut days = Vec::new();
                if is_weekly {
                    let weekday = today.weekday().num_days_from_monday();
                    let current_week_start = checked_sub_days(today, weekday, "week")?;
                    let weeks = last_days.div_ceil(7);
                    for i in 0..weeks {
                        let ws =
                            checked_sub_days(current_week_start, i.saturating_mul(7), "--last")?;
                        let we = checked_add_days_i64(ws, 6)?;
                        if we < started_date {
                            break;
                        }
                        if !week_has_eligible_day(ws, we, started_date, stopped_date) {
                            continue;
                        }
                        let entries = db.query_by_date_range_in_tz(ws, we, tz)?;
                        let taken = entries
                            .iter()
                            .filter(|m| dose_belongs_to_course(med, m, &all_courses, tz))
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
                        let day = checked_sub_days(today, i, "--last")?;
                        if day < started_date {
                            break;
                        }
                        if !is_med_eligible_on_date(med, day, tz) {
                            continue;
                        }
                        let eval = eval_day_for_med(db, med, &all_courses, day, tz)?;
                        days.push(DayAdherence {
                            date: day,
                            required: eval.required,
                            taken: eval.effective_taken,
                            adherent: eval.adherent,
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

fn week_has_eligible_day(
    week_start: NaiveDate,
    week_end: NaiveDate,
    started_date: NaiveDate,
    stopped_date: Option<NaiveDate>,
) -> bool {
    if week_end < started_date {
        return false;
    }
    if let Some(sd) = stopped_date
        && week_start >= sd
    {
        return false;
    }
    true
}

fn eval_day_for_med(
    db: &Database,
    med: &Medication,
    all_courses: &[Medication],
    day: NaiveDate,
    tz: &AppTz,
) -> Result<DayScheduleEval> {
    let entries = db.query_by_date_in_tz(day, tz)?;
    let takes: Vec<&Metric> = entries
        .iter()
        .filter(|m| dose_belongs_to_course(med, m, all_courses, tz))
        .collect();
    Ok(evaluate_day_schedule(med, &takes))
}

fn compute_adherence_window(
    db: &Database,
    med: &Medication,
    all_courses: &[Medication],
    today: NaiveDate,
    window: u32,
    tz: &AppTz,
) -> Result<Option<f64>> {
    let started_date = tz.date_of(med.started_at);
    let stopped_date = med.stopped_at.map(|t| tz.date_of(t));

    if med.frequency == Frequency::Weekly {
        let mut eligible = 0u32;
        let mut adherent_count = 0u32;
        let weekday = today.weekday().num_days_from_monday();
        let current_week_start = checked_sub_days(today, weekday, "week")?;
        let weeks = window.div_ceil(7);
        for i in 0..weeks {
            let week_start = checked_sub_days(current_week_start, i.saturating_mul(7), "window")?;
            let week_end = checked_add_days_i64(week_start, 6)?;
            if !week_has_eligible_day(week_start, week_end, started_date, stopped_date) {
                continue;
            }
            eligible += 1;
            let entries = db.query_by_date_range_in_tz(week_start, week_end, tz)?;
            let taken = entries
                .iter()
                .filter(|m| dose_belongs_to_course(med, m, all_courses, tz))
                .count();
            if taken >= 1 {
                adherent_count += 1;
            }
        }
        return if eligible == 0 {
            Ok(None)
        } else {
            Ok(Some(f64::from(adherent_count) / f64::from(eligible)))
        };
    }

    let mut total_required = 0u64;
    let mut total_satisfied = 0u64;

    for i in 0..window {
        let day = checked_sub_days(today, i, "window")?;
        if !is_med_eligible_on_date(med, day, tz) {
            continue;
        }
        let eval = eval_day_for_med(db, med, all_courses, day, tz)?;
        total_required += u64::from(eval.required);
        total_satisfied += u64::from(eval.effective_taken.min(eval.required));
    }

    if total_required == 0 {
        Ok(None)
    } else {
        Ok(Some(total_satisfied as f64 / total_required as f64))
    }
}
