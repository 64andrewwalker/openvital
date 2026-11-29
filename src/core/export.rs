use anyhow::Result;
use chrono::{DateTime, NaiveDate, Utc};
use serde::Deserialize;

use crate::core::tz::AppTz;
use crate::db::Database;
use crate::models::med::Medication;
use crate::models::metric::{Category, Metric, default_unit};

/// Export metrics to CSV format (system local timezone for date bounds).
pub fn to_csv(
    db: &Database,
    metric_type: Option<&str>,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
) -> Result<String> {
    let tz = AppTz::system_local();
    to_csv_in_tz(db, metric_type, from, to, &tz)
}

/// Export metrics to CSV format, evaluating `from`/`to` calendar dates in `tz`
/// while preserving UTC RFC3339 timestamps in the output.
pub fn to_csv_in_tz(
    db: &Database,
    metric_type: Option<&str>,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    tz: &AppTz,
) -> Result<String> {
    let entries = db.query_all_in_tz(metric_type, from, to, tz)?;
    let mut out = String::from("timestamp,type,value,unit,note,tags,source\n");
    for e in &entries {
        let note = e.note.as_deref().unwrap_or("");
        let tags = if e.tags.is_empty() {
            "[]".to_string()
        } else {
            serde_json::to_string(&e.tags)?
        };
        out.push_str(&format!(
            "{},{},{},{},{},{},{}\n",
            e.timestamp.to_rfc3339(),
            e.metric_type,
            e.value,
            e.unit,
            note,
            tags,
            e.source,
        ));
    }
    Ok(out)
}

/// Export metrics to JSON format (array of metric objects; system local timezone for date bounds).
pub fn to_json(
    db: &Database,
    metric_type: Option<&str>,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
) -> Result<String> {
    let tz = AppTz::system_local();
    to_json_in_tz(db, metric_type, from, to, &tz)
}

/// Export metrics to JSON format, evaluating `from`/`to` calendar dates in `tz`
/// while preserving UTC RFC3339 timestamps in the output.
pub fn to_json_in_tz(
    db: &Database,
    metric_type: Option<&str>,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    tz: &AppTz,
) -> Result<String> {
    let entries = db.query_all_in_tz(metric_type, from, to, tz)?;
    Ok(serde_json::to_string_pretty(&entries)?)
}

#[derive(Deserialize)]
struct ImportEntry {
    #[serde(rename = "type")]
    metric_type: String,
    value: f64,
    #[serde(default)]
    unit: Option<String>,
    #[serde(default)]
    timestamp: Option<String>,
    #[serde(default)]
    note: Option<String>,
    #[serde(default)]
    tags: Option<Vec<String>>,
    #[serde(default)]
    source: Option<String>,
}

/// Import metrics from JSON string (array of entries).
pub fn import_json(db: &Database, json_str: &str) -> Result<usize> {
    let entries: Vec<ImportEntry> = serde_json::from_str(json_str)?;
    let mut count = 0;
    for e in entries {
        if !e.value.is_finite() {
            anyhow::bail!("imported metric value must be finite");
        }
        let mut m = Metric::new(e.metric_type.clone(), e.value);
        if let Some(u) = e.unit
            && !u.trim().is_empty()
        {
            m.unit = u;
        }
        if let Some(ts) = &e.timestamp {
            m.timestamp = ts.parse::<DateTime<Utc>>()?;
        }
        m.note = e.note;
        m.tags = e.tags.unwrap_or_default();
        m.source = e.source.unwrap_or_else(|| "import".to_string());
        db.insert_metric(&m)?;
        count += 1;
    }
    Ok(count)
}

/// Export metrics and medications to JSON format (system local timezone for date bounds).
pub fn to_json_with_medications(
    db: &Database,
    metric_type: Option<&str>,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
) -> Result<String> {
    let tz = AppTz::system_local();
    to_json_with_medications_in_tz(db, metric_type, from, to, &tz)
}

/// Export metrics and medications to JSON format, evaluating `from`/`to` calendar dates in `tz`
/// while preserving UTC RFC3339 timestamps in the output.
pub fn to_json_with_medications_in_tz(
    db: &Database,
    metric_type: Option<&str>,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    tz: &AppTz,
) -> Result<String> {
    let entries = db.query_all_in_tz(metric_type, from, to, tz)?;
    let medications = db.list_medications(true)?; // include stopped for full export
    let combined = serde_json::json!({
        "metrics": entries,
        "medications": medications,
    });
    Ok(serde_json::to_string_pretty(&combined)?)
}

/// Import JSON with auto-detection of format (new combined or old array).
/// Returns (metric_count, medication_count).
pub fn import_json_auto(db: &Database, json_str: &str) -> Result<(usize, usize)> {
    let parsed: serde_json::Value = serde_json::from_str(json_str)?;

    // Check if it's an object with "metrics" and/or "medications" keys
    if let Some(obj) = parsed.as_object()
        && (obj.contains_key("metrics") || obj.contains_key("medications"))
    {
        let mut metric_count = 0;
        let mut med_count = 0;

        if let Some(metrics) = obj.get("metrics") {
            let entries_str = serde_json::to_string(metrics)?;
            metric_count = import_json(db, &entries_str)?;
        }
        if let Some(meds) = obj.get("medications") {
            med_count = import_medications(db, meds)?;
        }
        return Ok((metric_count, med_count));
    }

    // Otherwise it's an array (old format) -- treat as metrics
    let count = import_json(db, json_str)?;
    Ok((count, 0))
}

/// Import medications from a JSON value (array of Medication objects).
fn import_medications(db: &Database, meds_value: &serde_json::Value) -> Result<usize> {
    let meds: Vec<Medication> = serde_json::from_value(meds_value.clone())?;
    let mut count = 0;
    for med in meds {
        db.insert_medication(&med)?;
        count += 1;
    }
    Ok(count)
}

/// Import metrics from CSV string.
pub fn import_csv(db: &Database, csv_str: &str) -> Result<usize> {
    let mut lines = csv_str.lines();
    let _header = lines.next(); // skip header
    let mut count = 0;
    for line in lines {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.splitn(7, ',').collect();
        if fields.len() < 3 {
            continue;
        }
        let timestamp: DateTime<Utc> = fields[0].parse()?;
        let metric_type = fields[1].to_string();
        let value: f64 = fields[2].parse()?;
        let unit = if fields.len() > 3 && !fields[3].is_empty() {
            fields[3].to_string()
        } else {
            default_unit(&metric_type).to_string()
        };
        let note = if fields.len() > 4 && !fields[4].is_empty() {
            Some(fields[4].to_string())
        } else {
            None
        };
        let tags: Vec<String> = if fields.len() > 5 && !fields[5].is_empty() {
            serde_json::from_str(fields[5]).unwrap_or_default()
        } else {
            Vec::new()
        };
        let source = if fields.len() > 6 && !fields[6].is_empty() {
            fields[6].to_string()
        } else {
            "import".to_string()
        };

        let category = Category::from_type(&metric_type);
        let m = Metric {
            id: uuid::Uuid::new_v4().to_string(),
            timestamp,
            category,
            metric_type,
            value,
            unit,
            note,
            tags,
            source,
        };
        db.insert_metric(&m)?;
        count += 1;
    }
    Ok(count)
}
