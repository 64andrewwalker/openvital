use anyhow::{Result, bail};
use chrono::{NaiveDate, Utc};
use serde::Serialize;
use std::collections::BTreeMap;

use crate::core::tz::{AppTz, checked_sub_days, validate_supported_date};
use crate::core::units::{normalize_energy_to_kcal, validate_finite_non_negative};
use crate::db::Database;
use crate::models::config::Config;
use crate::models::meal::{Meal, MealPreset, MealSlot};
use crate::models::metric::Category;

fn validate_non_negative(name: &str, val: Option<f64>) -> Result<Option<f64>> {
    match val {
        Some(v) => Ok(Some(validate_finite_non_negative(name, v)?)),
        None => Ok(None),
    }
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn scale_opt(name: &str, v: Option<f64>, scale: f64) -> Result<Option<f64>> {
    match v {
        Some(x) => {
            let scaled = x * scale;
            let rounded = round1(scaled);
            if !scaled.is_finite() || !rounded.is_finite() || rounded < 0.0 {
                bail!("{name} overflowed to a non-finite value after scaling");
            }
            Ok(Some(rounded))
        }
        None => Ok(None),
    }
}

/// Daily calorie totals combining disjoint legacy `metrics.calories_in` (excluding medication rows,
/// normalizing `kJ` → `kcal`) and structured `meals.kcal`.
#[derive(Debug, Clone, Default)]
pub struct DailyCalories {
    pub legacy_kcal: f64,
    pub meal_kcal: f64,
}

impl DailyCalories {
    pub fn total_kcal(&self) -> f64 {
        self.legacy_kcal + self.meal_kcal
    }
}

/// Shared calorie reader helper across `meal summary`, `goal status`, `trend`, and `correlate`.
///
/// - Excludes `category = 'medication'` rows so medications named `calories_in` never pollute nutrition totals.
/// - Normalizes `kJ` → `kcal` (`/ 4.184`) and fails explicitly on incompatible energy units.
/// - Combines disjoint `metrics.calories_in` + `meals.kcal` per local calendar day in `tz`.
pub fn daily_calories_in_tz(
    db: &Database,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    tz: &AppTz,
) -> Result<BTreeMap<NaiveDate, DailyCalories>> {
    let mut per_day: BTreeMap<NaiveDate, DailyCalories> = BTreeMap::new();

    let metric_entries = db.query_all_in_tz(Some("calories_in"), from, to, tz)?;
    for m in &metric_entries {
        if m.category == Category::Medication {
            continue;
        }
        let kcal = normalize_energy_to_kcal(m.value, &m.unit)?;
        let day = tz.date_of(m.timestamp);
        per_day.entry(day).or_default().legacy_kcal += kcal;
    }

    let meals = match (from, to) {
        (Some(f), Some(t)) => db.query_meals_by_date_range_in_tz(f, t, tz)?,
        _ => db
            .query_all_meals()?
            .into_iter()
            .filter(|m| {
                let d = tz.date_of(m.timestamp);
                from.is_none_or(|f| d >= f) && to.is_none_or(|t| d <= t)
            })
            .collect(),
    };

    for m in &meals {
        if let Some(k) = m.kcal {
            validate_finite_non_negative("meal kcal", k)?;
            let day = tz.date_of(m.timestamp);
            per_day.entry(day).or_default().meal_kcal += k;
        }
    }

    Ok(per_day)
}

fn parse_tags(raw: Option<&str>) -> Vec<String> {
    raw.map(|s| {
        s.split(',')
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect()
    })
    .unwrap_or_default()
}

pub struct AddMealParams<'a> {
    pub slot: Option<&'a str>,
    pub name: Option<&'a str>,
    pub kcal: Option<f64>,
    pub protein_g: Option<f64>,
    pub carbs_g: Option<f64>,
    pub fat_g: Option<f64>,
    pub veggies_g: Option<f64>,
    pub fiber_g: Option<f64>,
    pub fruit_g: Option<f64>,
    pub tags: Option<&'a str>,
    pub note: Option<&'a str>,
    pub date: Option<&'a str>,
    pub source: Option<&'a str>,
    pub preset: Option<&'a str>,
    pub scale: Option<f64>,
}

pub struct EditMealParams<'a> {
    pub slot: Option<&'a str>,
    pub name: Option<&'a str>,
    pub kcal: Option<f64>,
    pub protein_g: Option<f64>,
    pub carbs_g: Option<f64>,
    pub fat_g: Option<f64>,
    pub veggies_g: Option<f64>,
    pub fiber_g: Option<f64>,
    pub fruit_g: Option<f64>,
    pub tags: Option<&'a str>,
    pub note: Option<&'a str>,
    pub date: Option<&'a str>,
    pub source: Option<&'a str>,
}

pub struct AddPresetParams<'a> {
    pub name: &'a str,
    pub slot: Option<&'a str>,
    pub kcal: Option<f64>,
    pub protein_g: Option<f64>,
    pub carbs_g: Option<f64>,
    pub fat_g: Option<f64>,
    pub veggies_g: Option<f64>,
    pub fiber_g: Option<f64>,
    pub fruit_g: Option<f64>,
    pub tags: Option<&'a str>,
    pub note: Option<&'a str>,
}

/// Add a meal entry (optionally starting from a saved preset with `--scale` and field overrides).
///
/// Metric consistency guard: meals are stored exclusively in the `meals` table and are NOT
/// duplicated into `metrics.calories_in`, avoiding double-counting while keeping legacy
/// `log calories_in` intact.
pub fn add_meal(db: &Database, config: &Config, params: AddMealParams<'_>) -> Result<Meal> {
    let tz = config.resolve_tz()?;

    let scale = params.scale.unwrap_or(1.0);
    if !scale.is_finite() || scale <= 0.0 {
        bail!("--scale must be a positive finite number");
    }

    let preset = if let Some(preset_name) = params.preset {
        match db.get_meal_preset_by_name(preset_name)? {
            Some(p) => Some(p),
            None => bail!("meal preset '{}' not found", preset_name),
        }
    } else {
        None
    };

    let slot: MealSlot = match (params.slot, preset.as_ref().and_then(|p| p.slot)) {
        (Some(s), _) => s.parse()?,
        (None, Some(s)) => s,
        (None, None) => bail!("--slot is required (breakfast, lunch, dinner, or snack)"),
    };

    let name = match (params.name, preset.as_ref().map(|p| p.name.as_str())) {
        (Some(n), _) if !n.trim().is_empty() => n.trim().to_string(),
        (_, Some(pn)) => pn.to_string(),
        _ => bail!("--name is required (or specify --preset)"),
    };

    let kcal = match validate_non_negative("kcal", params.kcal)? {
        Some(v) => Some(v),
        None => scale_opt("kcal", preset.as_ref().and_then(|p| p.kcal), scale)?,
    };
    let protein_g = match validate_non_negative("protein", params.protein_g)? {
        Some(v) => Some(v),
        None => scale_opt("protein", preset.as_ref().and_then(|p| p.protein_g), scale)?,
    };
    let carbs_g = match validate_non_negative("carbs", params.carbs_g)? {
        Some(v) => Some(v),
        None => scale_opt("carbs", preset.as_ref().and_then(|p| p.carbs_g), scale)?,
    };
    let fat_g = match validate_non_negative("fat", params.fat_g)? {
        Some(v) => Some(v),
        None => scale_opt("fat", preset.as_ref().and_then(|p| p.fat_g), scale)?,
    };
    let veggies_g = match validate_non_negative("veggies", params.veggies_g)? {
        Some(v) => Some(v),
        None => scale_opt("veggies", preset.as_ref().and_then(|p| p.veggies_g), scale)?,
    };
    let fiber_g = match validate_non_negative("fiber", params.fiber_g)? {
        Some(v) => Some(v),
        None => scale_opt("fiber", preset.as_ref().and_then(|p| p.fiber_g), scale)?,
    };
    let fruit_g = match validate_non_negative("fruit-g", params.fruit_g)? {
        Some(v) => Some(v),
        None => scale_opt("fruit-g", preset.as_ref().and_then(|p| p.fruit_g), scale)?,
    };

    let tags = if let Some(t) = params.tags {
        parse_tags(Some(t))
    } else {
        preset.as_ref().map(|p| p.tags.clone()).unwrap_or_default()
    };

    let note = match params.note {
        Some("") => None,
        Some(n) => Some(n.to_string()),
        None => preset.as_ref().and_then(|p| p.note.clone()),
    };

    let timestamp = if let Some(d) = params.date {
        tz.parse_date_or_timestamp(d)?
    } else {
        Utc::now()
    };

    let mut meal = Meal::new(slot, name);
    meal.timestamp = timestamp;
    meal.kcal = kcal;
    meal.protein_g = protein_g;
    meal.carbs_g = carbs_g;
    meal.fat_g = fat_g;
    meal.veggies_g = veggies_g;
    meal.fiber_g = fiber_g;
    meal.fruit_g = fruit_g;
    meal.tags = tags;
    meal.note = note;
    if let Some(src) = params.source {
        meal.source = src.to_string();
    }
    meal.preset_name = preset.map(|p| p.name);

    db.insert_meal(&meal)?;
    Ok(meal)
}

/// Partially update an existing meal by ID.
pub fn edit_meal(
    db: &Database,
    config: &Config,
    id: &str,
    params: EditMealParams<'_>,
) -> Result<Meal> {
    let tz = config.resolve_tz()?;
    let mut meal = db
        .get_meal_by_id(id)?
        .ok_or_else(|| anyhow::anyhow!("meal not found: {}", id))?;

    if let Some(s) = params.slot {
        meal.slot = s.parse()?;
    }
    if let Some(n) = params.name {
        if n.trim().is_empty() {
            bail!("meal name cannot be empty");
        }
        meal.name = n.trim().to_string();
    }
    if let Some(v) = validate_non_negative("kcal", params.kcal)? {
        meal.kcal = Some(v);
    }
    if let Some(v) = validate_non_negative("protein", params.protein_g)? {
        meal.protein_g = Some(v);
    }
    if let Some(v) = validate_non_negative("carbs", params.carbs_g)? {
        meal.carbs_g = Some(v);
    }
    if let Some(v) = validate_non_negative("fat", params.fat_g)? {
        meal.fat_g = Some(v);
    }
    if let Some(v) = validate_non_negative("veggies", params.veggies_g)? {
        meal.veggies_g = Some(v);
    }
    if let Some(v) = validate_non_negative("fiber", params.fiber_g)? {
        meal.fiber_g = Some(v);
    }
    if let Some(v) = validate_non_negative("fruit-g", params.fruit_g)? {
        meal.fruit_g = Some(v);
    }
    if let Some(t) = params.tags {
        meal.tags = parse_tags(Some(t));
    }
    if let Some(n) = params.note {
        meal.note = if n.is_empty() {
            None
        } else {
            Some(n.to_string())
        };
    }
    if let Some(d) = params.date {
        meal.timestamp = tz.parse_date_or_timestamp(d)?;
    }
    if let Some(src) = params.source {
        meal.source = src.to_string();
    }

    db.update_meal(&meal)?;
    Ok(meal)
}

/// Delete a meal by ID. Errors if not found.
pub fn delete_meal(db: &Database, id: &str) -> Result<()> {
    if !db.delete_meal(id)? {
        bail!("meal not found: {}", id);
    }
    Ok(())
}

/// List meals for a specific date, or for the last `days` days (inclusive of today), defaulting to today.
pub fn list_meals(
    db: &Database,
    config: &Config,
    date: Option<NaiveDate>,
    days: Option<u32>,
) -> Result<(NaiveDate, NaiveDate, Vec<Meal>)> {
    let tz = config.resolve_tz()?;
    if let Some(d) = date {
        validate_supported_date(d)?;
        let meals = db.query_meals_by_date_in_tz(d, &tz)?;
        return Ok((d, d, meals));
    }
    let today = tz.today();
    let span = days.unwrap_or(1).max(1);
    let from = checked_sub_days(today, span - 1, "--days")?;
    let meals = db.query_meals_by_date_range_in_tz(from, today, &tz)?;
    Ok((from, today, meals))
}

// ── Nutrition Totals, Targets & Summary ──────────────────────────────────────

#[derive(Debug, Clone, Default, Serialize)]
pub struct NutritionTotals {
    pub kcal: f64,
    pub protein_g: f64,
    pub carbs_g: f64,
    pub fat_g: f64,
    pub veggies_g: f64,
    pub fiber_g: f64,
    pub fruit_g: f64,
}

impl NutritionTotals {
    fn add_meal(&mut self, m: &Meal) {
        self.kcal += m.kcal.unwrap_or(0.0);
        self.protein_g += m.protein_g.unwrap_or(0.0);
        self.carbs_g += m.carbs_g.unwrap_or(0.0);
        self.fat_g += m.fat_g.unwrap_or(0.0);
        self.veggies_g += m.veggies_g.unwrap_or(0.0);
        self.fiber_g += m.fiber_g.unwrap_or(0.0);
        self.fruit_g += m.fruit_g.unwrap_or(0.0);
    }

    fn round_all(&mut self) {
        self.kcal = round1(self.kcal);
        self.protein_g = round1(self.protein_g);
        self.carbs_g = round1(self.carbs_g);
        self.fat_g = round1(self.fat_g);
        self.veggies_g = round1(self.veggies_g);
        self.fiber_g = round1(self.fiber_g);
        self.fruit_g = round1(self.fruit_g);
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SlotBreakdown {
    pub count: usize,
    pub kcal: f64,
    pub protein_g: f64,
    pub carbs_g: f64,
    pub fat_g: f64,
    pub veggies_g: f64,
    pub fiber_g: f64,
    pub fruit_g: f64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct NutritionTargets {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub calorie_budget: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protein_target_g: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fat_limit_g: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fruit_limit_g: Option<f64>,
    /// Documents where each target came from ("profile" or "goal").
    /// Precedence: `[profile]` config takes priority over active daily `goals`.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub sources: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct NutritionRemaining {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub calorie_remaining_kcal: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protein_remaining_g: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fat_remaining_g: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fruit_remaining_g: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MealSummary {
    pub date: String,
    pub timezone: String,
    pub meal_count: usize,
    pub totals: NutritionTotals,
    /// Legacy `log calories_in` metric entries on this date (disjoint from `meals`).
    pub legacy_calories_in_kcal: f64,
    /// Combined calories (`totals.kcal + legacy_calories_in_kcal`) with zero double-counting.
    pub effective_kcal: f64,
    pub by_slot: BTreeMap<String, SlotBreakdown>,
    pub targets: NutritionTargets,
    pub remaining: NutritionRemaining,
}

/// Compute a daily meal & nutrition summary for `date` (defaulting to today in configured timezone).
///
/// Target precedence:
/// 1. `[profile]` fields in `config.toml` (`calorie_budget`, `protein_target_g`, `fat_limit_g`, `fruit_limit_g`)
/// 2. Active daily goals in the `goals` table (`calories_in`, `protein_g`/`protein`, `fat_g`/`fat`, `fruit_g`/`fruit`)
pub fn summarize_date(
    db: &Database,
    config: &Config,
    date: Option<NaiveDate>,
) -> Result<MealSummary> {
    let tz = config.resolve_tz()?;
    let target_date = date.unwrap_or_else(|| tz.today());
    summarize_date_in_tz(db, config, target_date, &tz)
}

pub fn summarize_date_in_tz(
    db: &Database,
    config: &Config,
    date: NaiveDate,
    tz: &AppTz,
) -> Result<MealSummary> {
    let meals = db.query_meals_by_date_in_tz(date, tz)?;

    let mut totals = NutritionTotals::default();
    let mut by_slot: BTreeMap<String, SlotBreakdown> = BTreeMap::new();
    for slot in MealSlot::ALL {
        by_slot.insert(slot.to_string(), SlotBreakdown::default());
    }

    for m in &meals {
        totals.add_meal(m);
        let entry = by_slot.entry(m.slot.to_string()).or_default();
        entry.count += 1;
        entry.kcal += m.kcal.unwrap_or(0.0);
        entry.protein_g += m.protein_g.unwrap_or(0.0);
        entry.carbs_g += m.carbs_g.unwrap_or(0.0);
        entry.fat_g += m.fat_g.unwrap_or(0.0);
        entry.veggies_g += m.veggies_g.unwrap_or(0.0);
        entry.fiber_g += m.fiber_g.unwrap_or(0.0);
        entry.fruit_g += m.fruit_g.unwrap_or(0.0);
    }

    totals.round_all();
    for b in by_slot.values_mut() {
        b.kcal = round1(b.kcal);
        b.protein_g = round1(b.protein_g);
        b.carbs_g = round1(b.carbs_g);
        b.fat_g = round1(b.fat_g);
        b.veggies_g = round1(b.veggies_g);
        b.fiber_g = round1(b.fiber_g);
        b.fruit_g = round1(b.fruit_g);
    }

    // Shared calorie reader (excludes medication rows, normalizes kJ -> kcal).
    let cal_by_day = daily_calories_in_tz(db, Some(date), Some(date), tz)?;
    let legacy_calories_in_kcal =
        round1(cal_by_day.get(&date).map(|d| d.legacy_kcal).unwrap_or(0.0));
    let effective_kcal = round1(totals.kcal + legacy_calories_in_kcal);

    // Resolve targets: [profile] takes precedence over active daily goals.
    let active_goals = db.list_goals(true)?;
    let find_daily_goal = |names: &[&str]| -> Option<f64> {
        active_goals
            .iter()
            .find(|g| {
                g.timeframe == crate::models::goal::Timeframe::Daily
                    && names.contains(&g.metric_type.as_str())
            })
            .map(|g| g.target_value)
    };

    let mut sources = BTreeMap::new();
    let calorie_budget = if let Some(v) = config.profile.calorie_budget {
        sources.insert("calorie_budget".to_string(), "profile".to_string());
        Some(v)
    } else if let Some(v) = find_daily_goal(&["calories_in", "calories"]) {
        sources.insert("calorie_budget".to_string(), "goal".to_string());
        Some(v)
    } else {
        None
    };

    let protein_target_g = if let Some(v) = config.profile.protein_target_g {
        sources.insert("protein_target_g".to_string(), "profile".to_string());
        Some(v)
    } else if let Some(v) = find_daily_goal(&["protein_g", "protein"]) {
        sources.insert("protein_target_g".to_string(), "goal".to_string());
        Some(v)
    } else {
        None
    };

    let fat_limit_g = if let Some(v) = config.profile.fat_limit_g {
        sources.insert("fat_limit_g".to_string(), "profile".to_string());
        Some(v)
    } else if let Some(v) = find_daily_goal(&["fat_g", "fat"]) {
        sources.insert("fat_limit_g".to_string(), "goal".to_string());
        Some(v)
    } else {
        None
    };

    let fruit_limit_g = if let Some(v) = config.profile.fruit_limit_g {
        sources.insert("fruit_limit_g".to_string(), "profile".to_string());
        Some(v)
    } else if let Some(v) = find_daily_goal(&["fruit_g", "fruit"]) {
        sources.insert("fruit_limit_g".to_string(), "goal".to_string());
        Some(v)
    } else {
        None
    };

    let targets = NutritionTargets {
        calorie_budget,
        protein_target_g,
        fat_limit_g,
        fruit_limit_g,
        sources,
    };

    let remaining = NutritionRemaining {
        calorie_remaining_kcal: calorie_budget.map(|b| round1(b - effective_kcal)),
        protein_remaining_g: protein_target_g.map(|t| round1(t - totals.protein_g)),
        fat_remaining_g: fat_limit_g.map(|l| round1(l - totals.fat_g)),
        fruit_remaining_g: fruit_limit_g.map(|l| round1(l - totals.fruit_g)),
    };

    Ok(MealSummary {
        date: date.to_string(),
        timezone: tz.name(),
        meal_count: meals.len(),
        totals,
        legacy_calories_in_kcal,
        effective_kcal,
        by_slot,
        targets,
        remaining,
    })
}

/// Period-level meal summary for `report`.
#[derive(Debug, Clone, Serialize)]
pub struct PeriodMealSummary {
    pub meal_count: usize,
    pub days_with_meals: usize,
    pub total_kcal: f64,
    pub avg_daily_kcal: f64,
    pub avg_daily_protein_g: f64,
    pub avg_daily_carbs_g: f64,
    pub avg_daily_fat_g: f64,
    pub avg_daily_veggies_g: f64,
    pub avg_daily_fiber_g: f64,
    pub avg_daily_fruit_g: f64,
}

pub fn summarize_period_in_tz(
    db: &Database,
    from: NaiveDate,
    to: NaiveDate,
    tz: &AppTz,
) -> Result<Option<PeriodMealSummary>> {
    let meals = db.query_meals_by_date_range_in_tz(from, to, tz)?;
    if meals.is_empty() {
        return Ok(None);
    }

    let mut per_day: BTreeMap<NaiveDate, NutritionTotals> = BTreeMap::new();
    let mut totals = NutritionTotals::default();
    for m in &meals {
        totals.add_meal(m);
        per_day
            .entry(tz.date_of(m.timestamp))
            .or_default()
            .add_meal(m);
    }
    let days = per_day.len() as f64;
    Ok(Some(PeriodMealSummary {
        meal_count: meals.len(),
        days_with_meals: per_day.len(),
        total_kcal: round1(totals.kcal),
        avg_daily_kcal: round1(totals.kcal / days),
        avg_daily_protein_g: round1(totals.protein_g / days),
        avg_daily_carbs_g: round1(totals.carbs_g / days),
        avg_daily_fat_g: round1(totals.fat_g / days),
        avg_daily_veggies_g: round1(totals.veggies_g / days),
        avg_daily_fiber_g: round1(totals.fiber_g / days),
        avg_daily_fruit_g: round1(totals.fruit_g / days),
    }))
}

// ── Meal Presets ─────────────────────────────────────────────────────────────

pub fn add_preset(db: &Database, params: AddPresetParams<'_>) -> Result<MealPreset> {
    let name = params.name.trim();
    if name.is_empty() {
        bail!("preset name cannot be empty");
    }
    let slot = match params.slot {
        Some(s) => Some(s.parse()?),
        None => None,
    };

    let mut preset = MealPreset::new(name);
    preset.slot = slot;
    preset.kcal = validate_non_negative("kcal", params.kcal)?;
    preset.protein_g = validate_non_negative("protein", params.protein_g)?;
    preset.carbs_g = validate_non_negative("carbs", params.carbs_g)?;
    preset.fat_g = validate_non_negative("fat", params.fat_g)?;
    preset.veggies_g = validate_non_negative("veggies", params.veggies_g)?;
    preset.fiber_g = validate_non_negative("fiber", params.fiber_g)?;
    preset.fruit_g = validate_non_negative("fruit-g", params.fruit_g)?;
    preset.tags = parse_tags(params.tags);
    preset.note = params
        .note
        .filter(|n| !n.is_empty())
        .map(std::string::ToString::to_string);

    match db.insert_meal_preset(&preset) {
        Ok(()) => Ok(preset),
        Err(e) => {
            let msg = e.to_string();
            if msg.contains("UNIQUE") || msg.contains("unique") {
                bail!("meal preset '{}' already exists", name);
            }
            Err(e)
        }
    }
}

pub fn list_presets(db: &Database) -> Result<Vec<MealPreset>> {
    db.list_meal_presets()
}

pub fn delete_preset(db: &Database, name_or_id: &str) -> Result<()> {
    if !db.delete_meal_preset(name_or_id)? {
        bail!("meal preset '{}' not found", name_or_id);
    }
    Ok(())
}
