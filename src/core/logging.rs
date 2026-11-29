use anyhow::{Result, bail};
use chrono::{DateTime, NaiveDate, Utc};
use serde::Serialize;

use crate::core::tz::validate_supported_date;
use crate::db::Database;
use crate::models::config::Config;
use crate::models::metric::Metric;

/// Parameters for logging a single metric.
pub struct LogEntry<'a> {
    pub metric_type: &'a str,
    pub value: f64,
    pub note: Option<&'a str>,
    pub tags: Option<&'a str>,
    pub source: Option<&'a str>,
    pub date: Option<NaiveDate>,
}

/// Parameters for partially editing an existing metric entry.
pub struct EditLogParams<'a> {
    pub value: Option<f64>,
    pub note: Option<&'a str>,
    pub tags: Option<&'a str>,
    pub date: Option<&'a str>,
}

/// Stock reconciliation metadata when deleting a medication dose entry.
#[derive(Debug, Clone, Serialize)]
pub struct StockRestored {
    pub medication: String,
    pub remaining_stock: i64,
}

/// Result of `log delete`.
#[derive(Debug, Clone, Serialize)]
pub struct DeleteLogResult {
    pub id: String,
    pub deleted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stock_restored: Option<StockRestored>,
}

/// Result of `log purge`.
#[derive(Debug, Serialize)]
pub struct PurgeResult {
    pub dry_run: bool,
    pub before: String,
    pub timezone: String,
    pub matched: usize,
    pub deleted: usize,
}

/// Log a single metric with an explicit optional UTC timestamp (or local date via `LogEntry.date`).
pub fn log_metric_with_timestamp(
    db: &Database,
    config: &Config,
    entry: LogEntry<'_>,
    timestamp_override: Option<DateTime<Utc>>,
) -> Result<Metric> {
    if !entry.value.is_finite() {
        bail!("metric value must be a finite number");
    }
    let tz = config.resolve_tz()?;
    let resolved = config.resolve_alias(entry.metric_type);
    let mut m = Metric::new(resolved, entry.value);
    if let Some(n) = entry.note {
        m.note = Some(n.to_string());
    }
    if let Some(t) = entry.tags {
        m.tags = t
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
    }
    if let Some(s) = entry.source {
        m.source = s.to_string();
    }
    if let Some(ts) = timestamp_override {
        m.timestamp = ts;
    } else if let Some(d) = entry.date {
        validate_supported_date(d)?;
        m.timestamp = tz.local_date_to_utc_noon(d);
    }
    db.insert_metric(&m)?;
    Ok(m)
}

/// Log a single metric. Returns the created Metric.
pub fn log_metric(db: &Database, config: &Config, entry: LogEntry<'_>) -> Result<Metric> {
    log_metric_with_timestamp(db, config, entry, None)
}

/// Partially update an existing metric entry by ID, preserving untouched fields.
pub fn edit_metric(
    db: &Database,
    config: &Config,
    id: &str,
    params: EditLogParams<'_>,
) -> Result<Metric> {
    let tz = config.resolve_tz()?;
    let mut m = db
        .get_metric_by_id(id)?
        .ok_or_else(|| anyhow::anyhow!("log entry not found: {}", id))?;

    if let Some(raw_val) = params.value {
        if !raw_val.is_finite() {
            bail!("--value must be a finite number");
        }
        m.value = crate::core::units::from_input(raw_val, &m.metric_type, &config.units);
    }
    if let Some(note) = params.note {
        m.note = if note.is_empty() {
            None
        } else {
            Some(note.to_string())
        };
    }
    if let Some(tags) = params.tags {
        m.tags = tags
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
    }
    if let Some(date_str) = params.date {
        m.timestamp = tz.parse_date_or_timestamp(date_str)?;
    }

    db.update_metric(&m)?;
    Ok(m)
}

/// Delete a single metric entry by ID, reconciling medication stock atomically if it was a
/// medication dose row (`category = 'medication'`). Errors cleanly if not found.
pub fn delete_metric_with_reconcile(db: &Database, id: &str) -> Result<DeleteLogResult> {
    let Some(res) = db.delete_metric_reconcile_stock(id)? else {
        bail!("log entry not found: {}", id);
    };
    Ok(DeleteLogResult {
        id: id.to_string(),
        deleted: true,
        stock_restored: res
            .restored_stock
            .map(|(medication, remaining_stock)| StockRestored {
                medication,
                remaining_stock,
            }),
    })
}

/// Delete a single metric entry by ID. Errors cleanly if not found.
pub fn delete_metric(db: &Database, id: &str) -> Result<()> {
    delete_metric_with_reconcile(db, id)?;
    Ok(())
}

/// Purge metric entries strictly before `before` (local calendar date in configured timezone).
/// Without `confirmed`, performs a safe dry-run and deletes nothing.
pub fn purge_metrics(
    db: &Database,
    config: &Config,
    before: NaiveDate,
    confirmed: bool,
) -> Result<PurgeResult> {
    validate_supported_date(before)?;
    let tz = config.resolve_tz()?;
    if !confirmed {
        let matched = db.count_metrics_before(before, &tz)?;
        Ok(PurgeResult {
            dry_run: true,
            before: before.to_string(),
            timezone: tz.name(),
            matched,
            deleted: 0,
        })
    } else {
        let deleted = db.delete_metrics_before(before, &tz)?;
        Ok(PurgeResult {
            dry_run: false,
            before: before.to_string(),
            timezone: tz.name(),
            matched: deleted,
            deleted,
        })
    }
}

/// Log a blood pressure compound value (e.g., "120/80").
/// Parses the value, converts units, and creates two metric entries (systolic + diastolic).
#[allow(clippy::too_many_arguments)]
pub fn log_blood_pressure(
    db: &Database,
    config: &Config,
    value_str: &str,
    note: Option<&str>,
    tags: Option<&str>,
    source: Option<&str>,
    date: Option<NaiveDate>,
) -> Result<(Metric, Metric)> {
    log_blood_pressure_with_timestamp(db, config, value_str, note, tags, source, date, None)
}

#[allow(clippy::too_many_arguments)]
pub fn log_blood_pressure_with_timestamp(
    db: &Database,
    config: &Config,
    value_str: &str,
    note: Option<&str>,
    tags: Option<&str>,
    source: Option<&str>,
    date: Option<NaiveDate>,
    timestamp_override: Option<DateTime<Utc>>,
) -> Result<(Metric, Metric)> {
    let parts: Vec<&str> = value_str.split('/').collect();
    if parts.len() != 2 {
        anyhow::bail!("blood pressure format must be SYSTOLIC/DIASTOLIC (e.g., 120/80)");
    }
    let systolic: f64 = parts[0]
        .parse()
        .map_err(|_| anyhow::anyhow!("invalid systolic value"))?;
    let diastolic: f64 = parts[1]
        .parse()
        .map_err(|_| anyhow::anyhow!("invalid diastolic value"))?;

    let sys_metric = crate::core::units::from_input(systolic, "bp_systolic", &config.units);
    let dia_metric = crate::core::units::from_input(diastolic, "bp_diastolic", &config.units);

    let m1 = log_metric_with_timestamp(
        db,
        config,
        LogEntry {
            metric_type: "bp_systolic",
            value: sys_metric,
            note,
            tags,
            source,
            date,
        },
        timestamp_override,
    )?;
    let m2 = log_metric_with_timestamp(
        db,
        config,
        LogEntry {
            metric_type: "bp_diastolic",
            value: dia_metric,
            note,
            tags,
            source,
            date,
        },
        timestamp_override,
    )?;
    Ok((m1, m2))
}

/// Batch-log metrics from a JSON array string. Returns created Metrics.
pub fn log_batch(db: &Database, config: &Config, batch_json: &str) -> Result<Vec<Metric>> {
    log_batch_with_timestamp(db, config, batch_json, None)
}

/// Batch-log metrics from a JSON array string, applying `default_timestamp` to entries that
/// do not specify their own `date`/`timestamp`.
pub fn log_batch_with_timestamp(
    db: &Database,
    config: &Config,
    batch_json: &str,
    default_timestamp: Option<DateTime<Utc>>,
) -> Result<Vec<Metric>> {
    let tz = config.resolve_tz()?;
    let entries: Vec<serde_json::Value> = serde_json::from_str(batch_json)?;
    let mut results = Vec::new();

    for entry in &entries {
        let metric_type = entry["type"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("missing 'type' in batch entry"))?;
        let value = entry["value"]
            .as_f64()
            .ok_or_else(|| anyhow::anyhow!("missing 'value' in batch entry"))?;
        if !value.is_finite() {
            bail!("batch metric value must be a finite number");
        }
        let resolved = config.resolve_alias(metric_type);
        let value = crate::core::units::from_input(value, &resolved, &config.units);
        let mut m = Metric::new(resolved, value);
        if let Some(ts_str) = entry["timestamp"]
            .as_str()
            .or_else(|| entry["date"].as_str())
        {
            m.timestamp = tz.parse_date_or_timestamp(ts_str)?;
        } else if let Some(ts) = default_timestamp {
            m.timestamp = ts;
        }
        if let Some(n) = entry["note"].as_str() {
            m.note = Some(n.to_string());
        }
        if let Some(tags) = entry["tags"].as_array() {
            m.tags = tags
                .iter()
                .filter_map(|t| t.as_str().map(String::from))
                .collect();
        }
        db.insert_metric(&m)?;
        results.push(m);
    }

    Ok(results)
}

/// Convert simple batch format ("weight:72.5,sleep:7.5") to JSON array string.
pub fn parse_simple_batch(input: &str) -> Result<String> {
    let entries: Vec<serde_json::Value> = input
        .split(',')
        .map(|pair| {
            let parts: Vec<&str> = pair.trim().splitn(2, ':').collect();
            if parts.len() != 2 {
                anyhow::bail!("invalid batch entry: '{}' (expected type:value)", pair);
            }
            let value: f64 = parts[1]
                .parse()
                .map_err(|_| anyhow::anyhow!("invalid value in '{}'", pair))?;
            Ok(serde_json::json!({"type": parts[0].trim(), "value": value}))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(serde_json::to_string(&entries)?)
}
