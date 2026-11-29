use crate::core::context::ContextResult;
use crate::core::meal::MealSummary;
use crate::core::med::{DueMedication, MedStatus};
use crate::core::status::StatusData;
use crate::core::tz::AppTz;
use crate::models::Metric;
use crate::models::anomaly::{AnomalyResult, Severity};
use crate::models::config::{Profile, Units};
use crate::models::meal::{Meal, MealPreset};
use crate::models::med::Medication;
use crate::models::note::Note;

/// Format a value with its unit, handling scale units like "0-10" → "7/10".
fn format_value_with_unit(val: f64, unit: &str) -> String {
    match unit {
        "0-10" | "1-10" => format!("{}/10", val),
        "1-5" => format!("{}/5", val),
        "" => format!("{}", val),
        u => format!("{} {}", val, u),
    }
}

/// Pretty-print a single metric entry.
pub fn format_metric(m: &Metric) -> String {
    let ts = m.timestamp.format("%Y-%m-%d %H:%M");
    let mut line = format!("{} | {} = {} {}", ts, m.metric_type, m.value, m.unit);
    if let Some(ref note) = m.note {
        line.push_str(&format!("  # {}", note));
    }
    if !m.tags.is_empty() {
        line.push_str(&format!("  [{}]", m.tags.join(", ")));
    }
    line
}

/// Pretty-print a single metric entry, converting to user's preferred unit system.
pub fn format_metric_with_units(m: &Metric, user_units: &Units) -> String {
    let ts = m.timestamp.format("%Y-%m-%d %H:%M");
    let (display_val, display_unit) =
        crate::core::units::to_display(m.value, &m.metric_type, user_units);
    let value_display = format_value_with_unit(display_val, &display_unit);
    let mut line = format!("{} | {} = {}", ts, m.metric_type, value_display);
    if let Some(ref note) = m.note {
        line.push_str(&format!("  # {}", note));
    }
    if !m.tags.is_empty() {
        line.push_str(&format!("  [{}]", m.tags.join(", ")));
    }
    line
}

/// Pretty-print a single metric entry with unit conversion and local timezone timestamp.
pub fn format_metric_with_units_tz(m: &Metric, user_units: &Units, tz: &AppTz) -> String {
    let ts = tz.format_local(m.timestamp, "%Y-%m-%d %H:%M");
    let (display_val, display_unit) =
        crate::core::units::to_display(m.value, &m.metric_type, user_units);
    let value_display = format_value_with_unit(display_val, &display_unit);
    let mut line = format!("{} | {} = {}", ts, m.metric_type, value_display);
    if let Some(ref note) = m.note {
        line.push_str(&format!("  # {}", note));
    }
    if !m.tags.is_empty() {
        line.push_str(&format!("  [{}]", m.tags.join(", ")));
    }
    line
}

/// Format goal progress for human-readable output with unit conversion.
pub fn format_progress_human(status: &crate::core::goal::GoalStatus, units: &Units) -> String {
    let Some(current_raw) = status.current_value else {
        return "no data".to_string();
    };

    let (current, unit) = crate::core::units::to_display(current_raw, &status.metric_type, units);
    let (target, _) =
        crate::core::units::to_display(status.target_value, &status.metric_type, units);

    match status.direction.as_str() {
        "below" => {
            if current_raw <= status.target_value {
                format!("at target ({:.1} <= {:.1} {})", current, target, unit)
            } else {
                format!(
                    "{:.1} to go ({:.1} -> {:.1} {})",
                    current - target,
                    current,
                    target,
                    unit
                )
            }
        }
        "above" => {
            if current_raw >= status.target_value {
                format!("target met ({:.1} >= {:.1} {})", current, target, unit)
            } else {
                format!(
                    "{:.1} remaining ({:.1}/{:.1} {})",
                    target - current,
                    current,
                    target,
                    unit
                )
            }
        }
        "equal" => {
            if (current_raw - status.target_value).abs() < 0.01 {
                format!("at target ({:.1} {})", current, unit)
            } else {
                format!(
                    "current: {:.1} {}, target: {:.1} {}",
                    current, unit, target, unit
                )
            }
        }
        _ => status
            .progress
            .clone()
            .unwrap_or_else(|| "no data".to_string()),
    }
}

/// Pretty-print the status overview.
pub fn format_status(s: &StatusData, user_units: &Units) -> String {
    let mut out = format!("=== OpenVital Status — {} ===\n\n", s.date);
    if let (Some(w), Some(b)) = (s.profile.latest_weight_kg, s.profile.bmi) {
        let (display_w, display_wu) = crate::core::units::to_display(w, "weight", user_units);
        out.push_str(&format!(
            "Weight: {} {} | BMI: {} ({})\n",
            display_w,
            display_wu,
            b,
            s.profile.bmi_category.unwrap_or("?")
        ));
    }
    if s.today.logged.is_empty() {
        out.push_str("No entries logged today.");
    } else {
        let mut counts: Vec<(&str, usize)> = Vec::new();
        for t in &s.today.logged {
            if let Some(entry) = counts.iter_mut().find(|(name, _)| *name == t.as_str()) {
                entry.1 += 1;
            } else {
                counts.push((t.as_str(), 1));
            }
        }
        let parts: Vec<String> = counts
            .iter()
            .map(|(name, count)| format!("{}({})", name, count))
            .collect();
        out.push_str(&format!("Logged today: {}", parts.join(", ")));
    }

    if let Some(ref meals) = s.meals {
        out.push_str(&format!(
            "\nMeals today: {} | {:.0} kcal | P {:.0}g C {:.0}g F {:.0}g",
            meals.meal_count,
            meals.effective_kcal,
            meals.totals.protein_g,
            meals.totals.carbs_g,
            meals.totals.fat_g,
        ));
        if let Some(rem) = meals.remaining.calorie_remaining_kcal {
            out.push_str(&format!(" | {:.0} kcal left", rem));
        }
    }

    if !s.today.pain_alerts.is_empty() {
        out.push_str(&format!(
            "\nPain alerts: {} active",
            s.today.pain_alerts.len()
        ));
    }

    if s.streaks.logging_days > 0 {
        out.push_str(&format!(
            "\nLogging streak: {} day(s)",
            s.streaks.logging_days
        ));
    }

    for alert in &s.consecutive_pain_alerts {
        out.push_str(&format!(
            "\n!! {} above threshold for {} consecutive days (latest: {})",
            alert.metric_type, alert.consecutive_days, alert.latest_value
        ));
    }

    if let Some(ref meds) = s.medications {
        out.push_str(&format!("\nMedications: {} active", meds.active_count));
        if !meds.missed.is_empty() {
            out.push_str(&format!(" | Missed: {}", meds.missed.join(", ")));
        }
        if let Some(adherence) = meds.overall_adherence_7d {
            out.push_str(&format!(" | 7d adherence: {:.0}%", adherence * 100.0));
        }
    }

    out
}

/// Format medication list for human display.
pub fn format_med_list(meds: &[Medication], include_stopped: bool) -> String {
    if meds.is_empty() {
        return "No medications found.".to_string();
    }

    let header = if include_stopped {
        "All Medications"
    } else {
        "Active Medications"
    };
    let separator = "=".repeat(header.len());
    let mut out = format!("{}\n{}\n", header, separator);
    for med in meds {
        let dose_str = med.dose.as_deref().unwrap_or("");
        let route_str = med.route.to_string();
        let freq_display = match med.frequency.to_string().as_str() {
            "daily" => "daily",
            "2x_daily" => "2x daily",
            "3x_daily" => "3x daily",
            "weekly" => "weekly",
            "as_needed" => "as needed",
            _ => "unknown",
        }
        .to_string();
        let since = med.started_at.format("%b %d");
        let sched_part = if med.schedule.is_empty() {
            String::new()
        } else {
            format!("  [{}]", med.schedule.join(","))
        };
        let timing_part = med.timing.map(|t| format!("  ({})", t)).unwrap_or_default();
        let stock_part = match (med.stock, med.refill_at) {
            (Some(s), Some(r)) if s <= r => format!("  stock: {} [LOW <= {}]", s, r),
            (Some(s), _) => format!("  stock: {}", s),
            _ => String::new(),
        };
        let note_part = med
            .note
            .as_ref()
            .map(|n| format!("  \"{}\"", n))
            .unwrap_or_default();
        let stopped_marker = if !med.active { " [STOPPED]" } else { "" };

        out.push_str(&format!(
            "  {:<14}{} {}  {:<11}since {}{}{}{}{}{}",
            med.name,
            dose_str,
            route_str,
            freq_display,
            since,
            sched_part,
            timing_part,
            stock_part,
            note_part,
            stopped_marker,
        ));
        out.push('\n');
    }
    out.trim_end().to_string()
}

/// Format medication take confirmation.
pub fn format_med_take(name: &str, dose: &str, route: &str, timestamp: &str) -> String {
    format!(
        "Took {} {} ({})\n  Recorded at {}",
        name, dose, route, timestamp
    )
}

/// Format medication status overview.
pub fn format_med_status(statuses: &[MedStatus], date: chrono::NaiveDate) -> String {
    if statuses.is_empty() {
        return "No active medications.".to_string();
    }

    let header = format!("Medication Adherence \u{2014} {}", date.format("%b %d, %Y"));
    let separator = "=".repeat(header.len());
    let mut out = format!("{}\n{}\n", header, separator);

    for s in statuses {
        let taken_display = if let Some(req) = s.required_today {
            format!("{}/{} taken today", s.taken_today, req)
        } else {
            format!("{} taken today", s.taken_today)
        };

        let adherence_marker = if s.frequency == "as_needed" {
            "(as needed)".to_string()
        } else if let Some(true) = s.adherent_today {
            "OK".to_string()
        } else if let Some(false) = s.adherent_today {
            "MISSED".to_string()
        } else {
            String::new()
        };

        let streak_str = s
            .streak_days
            .map(|d| format!("streak: {} days", d))
            .unwrap_or_default();

        let adh_7d_str = s
            .adherence_7d
            .map(|a| format!("7d: {:.0}%", a * 100.0))
            .unwrap_or_default();

        let stock_str = match (s.stock, s.refill_at) {
            (Some(st), Some(r)) if s.low_stock => format!("stock: {} [REFILL <= {}]", st, r),
            (Some(st), _) => format!("stock: {}", st),
            _ => String::new(),
        };

        let parts: Vec<&str> = [
            taken_display.as_str(),
            adherence_marker.as_str(),
            streak_str.as_str(),
            adh_7d_str.as_str(),
            stock_str.as_str(),
        ]
        .iter()
        .filter(|p| !p.is_empty())
        .copied()
        .collect();

        out.push_str(&format!("  {:<14}{}\n", s.name, parts.join("    ")));
    }

    let adherence_values: Vec<f64> = statuses.iter().filter_map(|s| s.adherence_7d).collect();
    if !adherence_values.is_empty() {
        let overall = adherence_values.iter().sum::<f64>() / adherence_values.len() as f64;
        out.push_str(&format!(
            "\nOverall 7-day adherence: {:.0}%",
            overall * 100.0
        ));
    }

    out.trim_end().to_string()
}

/// Format medications due on a given date.
pub fn format_med_due(due: &[DueMedication], date: chrono::NaiveDate) -> String {
    let header = format!("Medications Due \u{2014} {}", date.format("%Y-%m-%d"));
    let separator = "=".repeat(header.len());
    if due.is_empty() {
        return format!(
            "{}\n{}\nAll scheduled medications taken!",
            header, separator
        );
    }

    let mut out = format!("{}\n{}\n", header, separator);
    for d in due {
        let dose = d.dose.as_deref().unwrap_or("");
        let slots = if d.due_slots.is_empty() {
            String::new()
        } else {
            format!("  slots: [{}]", d.due_slots.join(", "))
        };
        let timing = d
            .timing
            .as_ref()
            .map(|t| format!("  ({})", t))
            .unwrap_or_default();
        let stock = match (d.stock, d.refill_at) {
            (Some(st), Some(r)) if d.low_stock => format!("  stock: {} [LOW <= {}]", st, r),
            (Some(st), _) => format!("  stock: {}", st),
            _ => String::new(),
        };
        out.push_str(&format!(
            "  {:<14} {}  {}/{} taken ({} due){}{}{}\n",
            d.name, dose, d.taken_today, d.required_today, d.remaining_doses, slots, timing, stock
        ));
    }
    out.trim_end().to_string()
}

/// Format medication stop.
pub fn format_med_stop(name: &str, reason: Option<&str>) -> String {
    match reason {
        Some(r) => format!("Stopped {}: {}", name, r),
        None => format!("Stopped {}", name),
    }
}

/// Format a single meal entry.
pub fn format_meal(m: &Meal, tz: &AppTz) -> String {
    let ts = tz.format_local(m.timestamp, "%Y-%m-%d %H:%M");
    let mut macros = Vec::new();
    if let Some(v) = m.kcal {
        macros.push(format!("{:.0} kcal", v));
    }
    if let Some(v) = m.protein_g {
        macros.push(format!("P {:.1}g", v));
    }
    if let Some(v) = m.carbs_g {
        macros.push(format!("C {:.1}g", v));
    }
    if let Some(v) = m.fat_g {
        macros.push(format!("F {:.1}g", v));
    }
    if let Some(v) = m.veggies_g {
        macros.push(format!("veg {:.0}g", v));
    }
    if let Some(v) = m.fiber_g {
        macros.push(format!("fiber {:.1}g", v));
    }
    if let Some(v) = m.fruit_g {
        macros.push(format!("fruit {:.0}g", v));
    }
    let macro_str = if macros.is_empty() {
        String::new()
    } else {
        format!(" | {}", macros.join(", "))
    };
    let mut line = format!("{} | [{}] {}{}", ts, m.slot, m.name, macro_str);
    if let Some(ref note) = m.note {
        line.push_str(&format!("  # {}", note));
    }
    if !m.tags.is_empty() {
        line.push_str(&format!("  [{}]", m.tags.join(", ")));
    }
    line
}

/// Format daily meal summary.
pub fn format_meal_summary(s: &MealSummary) -> String {
    let mut out = format!("=== Meal Summary — {} ({}) ===\n", s.date, s.timezone);
    out.push_str(&format!(
        "Meals: {} | Total: {:.0} kcal | Protein: {:.1}g | Carbs: {:.1}g | Fat: {:.1}g | Veggies: {:.0}g | Fiber: {:.1}g | Fruit: {:.0}g\n",
        s.meal_count,
        s.totals.kcal,
        s.totals.protein_g,
        s.totals.carbs_g,
        s.totals.fat_g,
        s.totals.veggies_g,
        s.totals.fiber_g,
        s.totals.fruit_g,
    ));
    if s.legacy_calories_in_kcal > 0.0 {
        out.push_str(&format!(
            "Legacy calories_in: {:.0} kcal | Effective total: {:.0} kcal\n",
            s.legacy_calories_in_kcal, s.effective_kcal
        ));
    }

    let mut target_lines = Vec::new();
    if let (Some(b), Some(r)) = (s.targets.calorie_budget, s.remaining.calorie_remaining_kcal) {
        target_lines.push(format!(
            "Calories: {:.0}/{:.0} kcal (remaining: {:+.0} kcal)",
            s.effective_kcal, b, r
        ));
    }
    if let (Some(t), Some(r)) = (s.targets.protein_target_g, s.remaining.protein_remaining_g) {
        target_lines.push(format!(
            "Protein: {:.1}/{:.1}g (remaining: {:+.1}g)",
            s.totals.protein_g, t, r
        ));
    }
    if let (Some(l), Some(r)) = (s.targets.fat_limit_g, s.remaining.fat_remaining_g) {
        target_lines.push(format!(
            "Fat: {:.1}/{:.1}g limit (remaining: {:+.1}g)",
            s.totals.fat_g, l, r
        ));
    }
    if let (Some(l), Some(r)) = (s.targets.fruit_limit_g, s.remaining.fruit_remaining_g) {
        target_lines.push(format!(
            "Fruit: {:.0}/{:.0}g limit (remaining: {:+.0}g)",
            s.totals.fruit_g, l, r
        ));
    }
    if !target_lines.is_empty() {
        out.push_str("\nTargets:\n");
        for tl in target_lines {
            out.push_str(&format!("  {}\n", tl));
        }
    }

    out.push_str("\nBy Slot:\n");
    for (slot, b) in &s.by_slot {
        if b.count > 0 {
            out.push_str(&format!(
                "  {:<10} {} meal(s) | {:.0} kcal | P {:.1}g C {:.1}g F {:.1}g | veg {:.0}g fiber {:.1}g fruit {:.0}g\n",
                slot, b.count, b.kcal, b.protein_g, b.carbs_g, b.fat_g, b.veggies_g, b.fiber_g, b.fruit_g
            ));
        }
    }

    out.trim_end().to_string()
}

/// Format a meal preset list.
pub fn format_meal_presets(presets: &[MealPreset]) -> String {
    if presets.is_empty() {
        return "No meal presets saved.".to_string();
    }
    let mut out = String::from("=== Meal Presets ===\n");
    for p in presets {
        let slot = p.slot.map(|s| format!("[{}] ", s)).unwrap_or_default();
        let mut parts = Vec::new();
        if let Some(v) = p.kcal {
            parts.push(format!("{:.0} kcal", v));
        }
        if let Some(v) = p.protein_g {
            parts.push(format!("P {:.1}g", v));
        }
        if let Some(v) = p.carbs_g {
            parts.push(format!("C {:.1}g", v));
        }
        if let Some(v) = p.fat_g {
            parts.push(format!("F {:.1}g", v));
        }
        if let Some(v) = p.veggies_g {
            parts.push(format!("veg {:.0}g", v));
        }
        if let Some(v) = p.fiber_g {
            parts.push(format!("fiber {:.1}g", v));
        }
        if let Some(v) = p.fruit_g {
            parts.push(format!("fruit {:.0}g", v));
        }
        out.push_str(&format!("  {:<18} {}{}\n", p.name, slot, parts.join(", ")));
    }
    out.trim_end().to_string()
}

/// Format a single note.
pub fn format_note(n: &Note, tz: &AppTz) -> String {
    let ts = tz.format_local(n.timestamp, "%Y-%m-%d %H:%M");
    let mut line = format!("{} | [{}] {}", ts, n.category, n.text);
    if !n.tags.is_empty() {
        line.push_str(&format!("  [{}]", n.tags.join(", ")));
    }
    line
}

/// Format profile for human display.
pub fn format_profile(p: &Profile, timezone: &str) -> String {
    let mut out = format!("=== Personal Profile (timezone: {}) ===\n", timezone);
    if let Some(h) = p.height_cm {
        out.push_str(&format!("  Height:           {:.1} cm\n", h));
    }
    if let Some(ref s) = p.sex {
        out.push_str(&format!("  Sex:              {}\n", s));
    } else if let Some(ref g) = p.gender {
        out.push_str(&format!("  Gender:           {}\n", g));
    }
    if let Some(y) = p.birth_year {
        out.push_str(&format!("  Birth year:       {}\n", y));
    }
    if let Some(ref a) = p.activity_level {
        out.push_str(&format!("  Activity level:   {}\n", a));
    }
    if let Some(ref e) = p.primary_exercise {
        out.push_str(&format!("  Primary exercise: {}\n", e));
    }
    if let Some(v) = p.calorie_budget {
        out.push_str(&format!("  Calorie budget:   {:.0} kcal\n", v));
    }
    if let Some(v) = p.protein_target_g {
        out.push_str(&format!("  Protein target:   {:.1} g\n", v));
    }
    if let Some(v) = p.fat_limit_g {
        out.push_str(&format!("  Fat limit:        {:.1} g\n", v));
    }
    if let Some(v) = p.fruit_limit_g {
        out.push_str(&format!("  Fruit limit:      {:.0} g\n", v));
    }
    if !p.conditions.is_empty() {
        out.push_str(&format!(
            "  Conditions:       {}\n",
            p.conditions.join(", ")
        ));
    }
    if !p.dietary_rules.is_empty() {
        out.push_str(&format!(
            "  Dietary rules:    {}\n",
            p.dietary_rules.join(", ")
        ));
    }
    out.trim_end().to_string()
}

/// Format anomaly detection results for human display.
pub fn format_anomaly(result: &AnomalyResult) -> String {
    let mut out = format!(
        "=== Anomaly Scan ({} days, {} threshold) ===\n",
        result.period.days, result.threshold
    );

    if result.anomalies.is_empty() {
        out.push_str(&format!("\n{}", result.summary));
        return out;
    }

    for a in &result.anomalies {
        let severity_marker = match a.severity {
            Severity::Alert => "!!!",
            Severity::Warning => "!!",
            Severity::Info => "!",
        };
        out.push_str(&format!(
            "\n{} {} {:.1} (typical: {:.1}-{:.1}, {})",
            severity_marker, a.metric_type, a.value, a.baseline.q1, a.baseline.q3, a.deviation,
        ));
    }

    out.push_str(&format!("\n\n{}", result.summary));

    if !result.clean_types.is_empty() {
        out.push_str(&format!("\nNormal: {}", result.clean_types.join(", ")));
    }

    out
}

/// Format health context briefing for human display.
pub fn format_context(result: &ContextResult) -> String {
    let mut out = format!(
        "=== Health Context ({} days: {} to {}, tz: {}) ===\n",
        result.period.days, result.period.start, result.period.end, result.timezone
    );

    out.push_str(&format!("\n{}\n", result.summary));

    // Profile baseline (when any key fields are populated)
    let p = &result.profile;
    let has_profile = p.height_cm.is_some()
        || p.sex.is_some()
        || p.birth_year.is_some()
        || p.calorie_budget.is_some()
        || !p.conditions.is_empty()
        || !p.dietary_rules.is_empty();
    if has_profile {
        out.push_str("\n--- Profile ---\n");
        let mut parts = Vec::new();
        if let Some(h) = p.height_cm {
            parts.push(format!("height: {:.0}cm", h));
        }
        if let Some(ref s) = p.sex {
            parts.push(format!("sex: {}", s));
        }
        if let Some(y) = p.birth_year {
            parts.push(format!("born: {}", y));
        }
        if let Some(ref a) = p.activity_level {
            parts.push(format!("activity: {}", a));
        }
        if !parts.is_empty() {
            out.push_str(&format!("  {}\n", parts.join(" | ")));
        }
        let mut targets = Vec::new();
        if let Some(c) = p.calorie_budget {
            targets.push(format!("budget: {:.0} kcal", c));
        }
        if let Some(pr) = p.protein_target_g {
            targets.push(format!("protein: {:.0}g", pr));
        }
        if let Some(f) = p.fat_limit_g {
            targets.push(format!("fat <= {:.0}g", f));
        }
        if let Some(fr) = p.fruit_limit_g {
            targets.push(format!("fruit <= {:.0}g", fr));
        }
        if !targets.is_empty() {
            out.push_str(&format!("  Targets: {}\n", targets.join(" | ")));
        }
        if !p.conditions.is_empty() {
            out.push_str(&format!("  Conditions: {}\n", p.conditions.join(", ")));
        }
        if !p.dietary_rules.is_empty() {
            out.push_str(&format!(
                "  Dietary rules: {}\n",
                p.dietary_rules.join(", ")
            ));
        }
    }

    // Today's Nutrition
    let n = &result.nutrition;
    if n.meal_count > 0 || n.effective_kcal > 0.0 || n.targets.calorie_budget.is_some() {
        out.push_str("\n--- Today's Nutrition ---\n");
        out.push_str(&format!(
            "  {} meal(s) | {:.0} kcal | P {:.1}g C {:.1}g F {:.1}g | veg {:.0}g fiber {:.1}g fruit {:.0}g\n",
            n.meal_count,
            n.effective_kcal,
            n.totals.protein_g,
            n.totals.carbs_g,
            n.totals.fat_g,
            n.totals.veggies_g,
            n.totals.fiber_g,
            n.totals.fruit_g,
        ));
        if let Some(rem) = n.remaining.calorie_remaining_kcal {
            out.push_str(&format!("  Calorie remaining: {:+.0} kcal\n", rem));
        }
    }

    // Metrics
    if !result.metrics.is_empty() {
        out.push_str("\n--- Metrics ---\n");
        let mut sorted_keys: Vec<&String> = result.metrics.keys().collect();
        sorted_keys.sort();
        for key in sorted_keys {
            let m = &result.metrics[key];
            out.push_str(&format!("  {}: {}\n", key, m.summary));
        }
    }

    // Goals
    if !result.goals.is_empty() {
        out.push_str("\n--- Goals ---\n");
        for g in &result.goals {
            let status = if g.is_met { "MET" } else { "..." };
            out.push_str(&format!("  [{}] {}\n", status, g.summary));
        }
    }

    // Medications
    if let Some(ref meds) = result.medications {
        out.push_str(&format!("\n--- Medications ---\n  {}\n", meds.summary));
        if !meds.due.is_empty() {
            out.push_str("  Due today:\n");
            for d in &meds.due {
                let slots = if d.due_slots.is_empty() {
                    String::new()
                } else {
                    format!(" [{}]", d.due_slots.join(", "))
                };
                out.push_str(&format!(
                    "    - {} ({} remaining){}\n",
                    d.name, d.remaining_doses, slots
                ));
            }
        }
    }

    // Recent Notes
    if !result.notes.is_empty() {
        let note_tz =
            AppTz::resolve(Some(&result.timezone)).unwrap_or_else(|_| AppTz::system_local());
        out.push_str("\n--- Recent Notes ---\n");
        for note in &result.notes {
            let date_str = note_tz.format_local(note.timestamp, "%Y-%m-%d");
            out.push_str(&format!(
                "  [{} | {}] {}\n",
                date_str, note.category, note.text
            ));
        }
    }

    // Streaks
    if result.streaks.logging_days > 0 {
        out.push_str(&format!(
            "\n--- Streaks ---\n  Logging: {} day(s)\n",
            result.streaks.logging_days
        ));
    }

    // Alerts
    if !result.alerts.is_empty() {
        out.push_str("\n--- Alerts ---\n");
        for a in &result.alerts {
            out.push_str(&format!("  [{}] {}\n", a.alert_type, a.message));
        }
    }

    out.trim_end().to_string()
}
