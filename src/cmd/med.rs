use anyhow::Result;
use chrono::NaiveDate;
use serde_json::json;

use openvital::core::med::{AddMedicationParams, EditMedicationParams, MedExtraOptions};
use openvital::db::Database;
use openvital::models::config::Config;
use openvital::output;

#[allow(clippy::too_many_arguments)]
pub fn run_add(
    name: &str,
    dose: Option<&str>,
    freq: &str,
    route: &str,
    note: Option<&str>,
    started: Option<NaiveDate>,
    schedule: Option<&str>,
    timing: Option<&str>,
    stock: Option<i64>,
    refill_at: Option<i64>,
    human: bool,
) -> Result<()> {
    let config = Config::load()?;
    let tz = config.resolve_tz()?;
    let resolved = config.resolve_alias(name);
    let db = Database::open(&Config::db_path())?;

    let params = AddMedicationParams {
        name: &resolved,
        dose,
        freq,
        route: Some(route),
        note,
        started,
    };
    let extra = MedExtraOptions {
        schedule,
        timing,
        stock,
        refill_at,
    };
    let medication =
        openvital::core::med::add_medication_with_options(&db, &config, params, extra)?;

    if human {
        let dose_str = medication.dose.as_deref().unwrap_or("(no dose)");
        let sched_str = if medication.schedule.is_empty() {
            String::new()
        } else {
            format!(" [{}]", medication.schedule.join(","))
        };
        let timing_str = medication
            .timing
            .map(|t| format!(" ({})", t))
            .unwrap_or_default();
        let stock_str = medication
            .stock
            .map(|s| format!(" stock: {}", s))
            .unwrap_or_default();
        let note_str = medication
            .note
            .as_ref()
            .map(|n| format!("  \"{}\"", n))
            .unwrap_or_default();
        println!(
            "Added {} {} {} {} since {}{}{}{}{}",
            medication.name,
            dose_str,
            medication.route,
            medication.frequency,
            tz.format_local(medication.started_at, "%b %d"),
            sched_str,
            timing_str,
            stock_str,
            note_str,
        );
    } else {
        let out = output::success(
            "med_add",
            json!({
                "id": medication.id,
                "name": medication.name,
                "dose": medication.dose,
                "route": medication.route,
                "frequency": medication.frequency,
                "schedule": medication.schedule,
                "timing": medication.timing,
                "stock": medication.stock,
                "refill_at": medication.refill_at,
                "active": medication.active,
                "started_at": medication.started_at.to_rfc3339(),
            }),
        );
        println!("{}", serde_json::to_string(&out)?);
    }
    Ok(())
}

pub fn run_edit(name: &str, params: EditMedicationParams<'_>, human: bool) -> Result<()> {
    let config = Config::load()?;
    let db = Database::open(&Config::db_path())?;

    let med = openvital::core::med::edit_medication(&db, &config, name, params)?;

    if human {
        let mut extras = Vec::new();
        if !med.schedule.is_empty() {
            extras.push(format!("schedule=[{}]", med.schedule.join(",")));
        }
        if let Some(t) = med.timing {
            extras.push(format!("timing={}", t));
        }
        if let Some(s) = med.stock {
            extras.push(format!("stock={}", s));
        }
        if let Some(r) = med.refill_at {
            extras.push(format!("refill_at={}", r));
        }
        let extra_str = if extras.is_empty() {
            String::new()
        } else {
            format!(" ({})", extras.join(", "))
        };
        println!("Updated medication {}{}", med.name, extra_str);
    } else {
        let out = output::success("med_edit", json!({ "medication": med }));
        println!("{}", serde_json::to_string(&out)?);
    }
    Ok(())
}

pub fn run_take(
    name: &str,
    dose: Option<&str>,
    note: Option<&str>,
    tags: Option<&str>,
    date_str: Option<&str>,
    human: bool,
) -> Result<()> {
    let config = Config::load()?;
    let tz = config.resolve_tz()?;
    let db = Database::open(&Config::db_path())?;

    let ts_override = match date_str {
        Some(s) => Some(tz.parse_date_or_timestamp(s)?),
        None => None,
    };

    let (metric, medication) = openvital::core::med::take_medication_with_timestamp(
        &db,
        &config,
        name,
        dose,
        note,
        tags,
        ts_override,
    )?;

    let is_stopped = !medication.active;
    let low_stock = medication.is_low_stock();
    let refill_alert = if low_stock {
        Some(format!(
            "Low stock for {}: {} remaining (refill threshold: {})",
            medication.name,
            medication.stock.unwrap_or(0),
            medication.refill_at.unwrap_or(0)
        ))
    } else {
        None
    };

    if human {
        if is_stopped {
            eprintln!(
                "Warning: Medication '{}' is stopped. Recording anyway.",
                medication.name
            );
        }
        let dose_str = dose
            .map(String::from)
            .or(medication.dose.clone())
            .unwrap_or_else(|| "1 dose".to_string());
        let ts = tz.format_local(metric.timestamp, "%b %d, %Y %H:%M");
        println!(
            "{}",
            openvital::output::human::format_med_take(
                &medication.name,
                &dose_str,
                &medication.route.to_string(),
                &ts,
            )
        );
        if let Some(stock) = medication.stock {
            println!("  Remaining stock: {}", stock);
        }
        if let Some(ref alert) = refill_alert {
            println!("  !! {}", alert);
        }
    } else {
        let mut data = json!({
            "medication": medication.name,
            "dose": dose.map(String::from).or(medication.dose),
            "route": medication.route,
            "entry": {
                "id": metric.id,
                "timestamp": metric.timestamp.to_rfc3339(),
                "type": metric.metric_type,
                "value": metric.value,
                "unit": metric.unit,
                "note": metric.note,
            }
        });
        if let Some(stock) = medication.stock {
            data["remaining_stock"] = json!(stock);
            data["low_stock"] = json!(low_stock);
        }
        if let Some(ref alert) = refill_alert {
            data["refill_alert"] = json!(alert);
        }
        if is_stopped {
            data["warning"] = json!(format!(
                "Medication '{}' is stopped. Recording anyway.",
                medication.name
            ));
            eprintln!(
                "Warning: Medication '{}' is stopped. Recording anyway.",
                medication.name
            );
        }
        let out = output::success("med_take", data);
        println!("{}", serde_json::to_string(&out)?);
    }
    Ok(())
}

pub fn run_due(date_str: Option<&str>, human: bool) -> Result<()> {
    let config = Config::load()?;
    let tz = config.resolve_tz()?;
    let db = Database::open(&Config::db_path())?;

    let date = match date_str {
        Some(s) => Some(tz.parse_date(s)?),
        None => None,
    };

    let (target_date, due) = openvital::core::med::due_medications(&db, &config, date)?;

    if human {
        println!(
            "{}",
            openvital::output::human::format_med_due(&due, target_date)
        );
    } else {
        let out = output::success(
            "med_due",
            json!({
                "date": target_date.to_string(),
                "timezone": tz.name(),
                "count": due.len(),
                "due": due,
            }),
        );
        println!("{}", serde_json::to_string(&out)?);
    }
    Ok(())
}

pub fn run_list(all: bool, human: bool) -> Result<()> {
    let db = Database::open(&Config::db_path())?;

    let meds = openvital::core::med::list_medications(&db, all)?;

    if human {
        println!("{}", openvital::output::human::format_med_list(&meds, all));
    } else {
        let count = meds.len();
        let out = output::success(
            "med_list",
            json!({
                "medications": meds,
                "count": count,
            }),
        );
        println!("{}", serde_json::to_string(&out)?);
    }
    Ok(())
}

pub fn run_stop(
    name: &str,
    reason: Option<&str>,
    date_str: Option<&str>,
    human: bool,
) -> Result<()> {
    let config = Config::load()?;
    let tz = config.resolve_tz()?;
    let resolved = config.resolve_alias(name);
    let db = Database::open(&Config::db_path())?;

    let date = match date_str {
        Some(s) => Some(tz.parse_date(s)?),
        None => None,
    };

    let stopped = openvital::core::med::stop_medication_in_tz(&db, &resolved, reason, date, &tz)?;

    if !stopped {
        anyhow::bail!("Medication '{}' not found or already stopped.", resolved);
    }

    if human {
        println!(
            "{}",
            openvital::output::human::format_med_stop(&resolved, reason)
        );
    } else {
        let out = output::success(
            "med_stop",
            json!({
                "name": resolved,
                "stopped": true,
                "reason": reason,
            }),
        );
        println!("{}", serde_json::to_string(&out)?);
    }
    Ok(())
}

pub fn run_remove(name: &str, yes: bool, human: bool) -> Result<()> {
    let config = Config::load()?;
    let resolved = config.resolve_alias(name);
    let db = Database::open(&Config::db_path())?;

    if !yes {
        eprint!(
            "Permanently delete medication '{}'? Metric history will be preserved. [y/N] ",
            resolved
        );
        use std::io::{self, BufRead, Write};
        io::stderr().flush().ok();
        let mut buf = String::new();
        let bytes = io::stdin().lock().read_line(&mut buf)?;
        if bytes == 0 || !buf.trim().eq_ignore_ascii_case("y") {
            anyhow::bail!("Aborted.");
        }
    }

    let removed = openvital::core::med::remove_medication(&db, &resolved)?;

    if !removed {
        anyhow::bail!("Medication '{}' not found.", resolved);
    }

    if human {
        println!("Removed medication: {}", resolved);
    } else {
        let out = output::success(
            "med_remove",
            json!({
                "name": resolved,
                "removed": true,
            }),
        );
        println!("{}", serde_json::to_string(&out)?);
    }
    Ok(())
}

pub fn run_status(
    name: Option<&str>,
    last: u32,
    date_str: Option<&str>,
    human: bool,
) -> Result<()> {
    let config = Config::load()?;
    let tz = config.resolve_tz()?;
    let resolved = name.map(|n| config.resolve_alias(n));
    let db = Database::open(&Config::db_path())?;

    let today = match date_str {
        Some(s) => tz.parse_date(s)?,
        None => tz.today(),
    };

    let statuses = openvital::core::med::adherence_status_for_date_in_tz(
        &db,
        resolved.as_deref(),
        last,
        today,
        &tz,
    )?;

    if human {
        println!(
            "{}",
            openvital::output::human::format_med_status(&statuses, today)
        );
    } else {
        let data = if name.is_some() && statuses.len() == 1 {
            json!(statuses.into_iter().next().unwrap())
        } else {
            let adherence_values: Vec<f64> =
                statuses.iter().filter_map(|s| s.adherence_7d).collect();
            let overall = if adherence_values.is_empty() {
                None
            } else {
                Some(adherence_values.iter().sum::<f64>() / adherence_values.len() as f64)
            };
            let refill_alerts: Vec<String> = statuses
                .iter()
                .filter(|s| s.low_stock)
                .map(|s| {
                    format!(
                        "Low stock for {}: {} remaining (refill threshold: {})",
                        s.name,
                        s.stock.unwrap_or(0),
                        s.refill_at.unwrap_or(0)
                    )
                })
                .collect();
            json!({
                "date": today.format("%Y-%m-%d").to_string(),
                "timezone": tz.name(),
                "medications": statuses,
                "overall_adherence_7d": overall,
                "refill_alerts": refill_alerts,
            })
        };
        let out = output::success("med_status", data);
        println!("{}", serde_json::to_string(&out)?);
    }
    Ok(())
}
