use anyhow::Result;
use chrono::NaiveDate;
use serde_json::json;

use openvital::core::logging::{EditLogParams, LogEntry};
use openvital::db::Database;
use openvital::models::config::Config;
use openvital::output;
use openvital::output::human;

pub fn run(
    metric_type: &str,
    value_str: &str,
    note: Option<&str>,
    tags: Option<&str>,
    source: Option<&str>,
    date_str: Option<&str>,
    human_flag: bool,
) -> Result<()> {
    let config = Config::load()?;
    let tz = config.resolve_tz()?;
    let db = Database::open(&Config::db_path())?;
    let resolved_type = config.resolve_alias(metric_type);

    let ts_override = match date_str {
        Some(s) => Some(tz.parse_date_or_timestamp(s)?),
        None => None,
    };

    // Check for blood pressure compound value (e.g., "120/80")
    if (resolved_type == "blood_pressure" || resolved_type == "bp") && value_str.contains('/') {
        let (m1, m2) = openvital::core::logging::log_blood_pressure_with_timestamp(
            &db,
            &config,
            value_str,
            note,
            tags,
            source,
            None,
            ts_override,
        )?;

        if human_flag {
            println!(
                "Logged: {}",
                human::format_metric_with_units_tz(&m1, &config.units, &tz)
            );
            println!(
                "Logged: {}",
                human::format_metric_with_units_tz(&m2, &config.units, &tz)
            );
        } else {
            let out = output::success(
                "log",
                json!({
                    "entries": [
                        {"id": m1.id, "type": m1.metric_type, "value": m1.value, "unit": m1.unit},
                        {"id": m2.id, "type": m2.metric_type, "value": m2.value, "unit": m2.unit}
                    ]
                }),
            );
            println!("{}", serde_json::to_string(&out)?);
        }
        return Ok(());
    }

    // Normal single-value log
    let parsed: f64 = value_str
        .parse()
        .map_err(|_| anyhow::anyhow!("invalid value: {}", value_str))?;
    let value = openvital::core::units::from_input(parsed, &resolved_type, &config.units);
    let m = openvital::core::logging::log_metric_with_timestamp(
        &db,
        &config,
        LogEntry {
            metric_type: &resolved_type,
            value,
            note,
            tags,
            source,
            date: None,
        },
        ts_override,
    )?;

    if human_flag {
        println!(
            "Logged: {}",
            human::format_metric_with_units_tz(&m, &config.units, &tz)
        );
    } else {
        let out = output::success(
            "log",
            json!({
                "entry": {
                    "id": m.id,
                    "timestamp": m.timestamp.to_rfc3339(),
                    "type": m.metric_type,
                    "value": m.value,
                    "unit": m.unit
                }
            }),
        );
        println!("{}", serde_json::to_string(&out)?);
    }
    Ok(())
}

pub fn run_batch(batch_input: &str, date_str: Option<&str>, human_flag: bool) -> Result<()> {
    let config = Config::load()?;
    let tz = config.resolve_tz()?;
    let db = Database::open(&Config::db_path())?;

    let default_ts = match date_str {
        Some(s) => Some(tz.parse_date_or_timestamp(s)?),
        None => None,
    };

    let batch_json = if batch_input.trim_start().starts_with('[') {
        batch_input.to_string()
    } else {
        openvital::core::logging::parse_simple_batch(batch_input)?
    };

    let metrics =
        openvital::core::logging::log_batch_with_timestamp(&db, &config, &batch_json, default_ts)?;

    if human_flag {
        for m in &metrics {
            println!(
                "Logged: {}",
                human::format_metric_with_units_tz(m, &config.units, &tz)
            );
        }
    } else {
        let entries: Vec<_> = metrics
            .iter()
            .map(|m| {
                json!({
                    "id": m.id,
                    "type": m.metric_type,
                    "value": m.value,
                    "unit": m.unit
                })
            })
            .collect();
        let out = output::success("log", json!({ "entries": entries }));
        println!("{}", serde_json::to_string(&out)?);
    }
    Ok(())
}

pub fn run_delete(id: &str, human_flag: bool) -> Result<()> {
    let db = Database::open(&Config::db_path())?;
    let res = openvital::core::logging::delete_metric_with_reconcile(&db, id)?;

    if human_flag {
        println!("Deleted log entry: {}", res.id);
        if let Some(ref sr) = res.stock_restored {
            println!(
                "  Reconciled stock for {}: {} remaining",
                sr.medication, sr.remaining_stock
            );
        }
    } else {
        let out = output::success("log_delete", serde_json::to_value(&res)?);
        println!("{}", serde_json::to_string(&out)?);
    }
    Ok(())
}

pub fn run_edit(
    id: &str,
    value: Option<f64>,
    note: Option<&str>,
    tags: Option<&str>,
    date: Option<&str>,
    human_flag: bool,
) -> Result<()> {
    let config = Config::load()?;
    let tz = config.resolve_tz()?;
    let db = Database::open(&Config::db_path())?;

    let updated = openvital::core::logging::edit_metric(
        &db,
        &config,
        id,
        EditLogParams {
            value,
            note,
            tags,
            date,
        },
    )?;

    if human_flag {
        println!(
            "Updated: {}",
            human::format_metric_with_units_tz(&updated, &config.units, &tz)
        );
    } else {
        let out = output::success("log_edit", json!({ "entry": updated }));
        println!("{}", serde_json::to_string(&out)?);
    }
    Ok(())
}

pub fn run_purge(before: NaiveDate, yes: bool, human_flag: bool) -> Result<()> {
    let config = Config::load()?;
    let db = Database::open(&Config::db_path())?;

    let res = openvital::core::logging::purge_metrics(&db, &config, before, yes)?;

    if human_flag {
        if res.dry_run {
            println!(
                "Dry run: would delete {} entry/entries before {} ({}). Re-run with --yes to confirm.",
                res.matched, res.before, res.timezone
            );
        } else {
            println!(
                "Deleted {} entry/entries before {} ({}).",
                res.deleted, res.before, res.timezone
            );
        }
    } else {
        let out = output::success("log_purge", serde_json::to_value(&res)?);
        println!("{}", serde_json::to_string(&out)?);
    }
    Ok(())
}
