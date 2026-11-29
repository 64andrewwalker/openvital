use anyhow::{Context, Result, bail};
use chrono::{DateTime, NaiveDate, Utc};
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

use crate::core::tz::AppTz;
use crate::db::Database;
use crate::models::config::Config;
use crate::models::metric::Metric;

const APPLE_HEALTH_SOURCE: &str = "apple_health";

#[derive(Debug, Serialize)]
pub struct AppleHealthImportResult {
    pub imported: usize,
    pub skipped_duplicates: usize,
    pub by_type: BTreeMap<String, usize>,
}

/// Import Apple Health data from either an `export.xml` file or a `.zip` archive
/// containing `apple_health_export/export.xml` (or any `*export.xml`).
///
/// Supported record types:
/// - `HKQuantityTypeIdentifierBodyMass` → `weight` (kg, auto-converts lb → kg)
/// - `HKQuantityTypeIdentifierStepCount` → `steps` (aggregated per local day in configured tz)
/// - `HKCategoryTypeIdentifierSleepAnalysis` → `sleep_hours` (asleep segments summed per wake local date)
/// - `HKQuantityTypeIdentifierHeartRate` → `heart_rate` (bpm)
///
/// Deduplication: exact `(type, timestamp, value, source="apple_health")` duplicates are skipped,
/// making re-imports idempotent.
pub fn import_file(db: &Database, config: &Config, path: &Path) -> Result<AppleHealthImportResult> {
    let tz = config.resolve_tz()?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_lowercase());

    if ext.as_deref() == Some("zip") {
        let file = File::open(path)
            .with_context(|| format!("failed to open zip file '{}'", path.display()))?;
        let mut archive = zip::ZipArchive::new(file)
            .with_context(|| format!("failed to read zip archive '{}'", path.display()))?;
        let mut xml_index = None;
        for i in 0..archive.len() {
            let entry = archive.by_index(i)?;
            let name = entry.name();
            if name.ends_with("export.xml") && !name.starts_with("__MACOSX") {
                xml_index = Some(i);
                break;
            }
        }
        let idx = xml_index
            .ok_or_else(|| anyhow::anyhow!("no export.xml found in '{}'", path.display()))?;
        let entry = archive.by_index(idx)?;
        let reader = BufReader::new(entry);
        import_xml_reader(db, reader, &tz)
    } else {
        let file = File::open(path)
            .with_context(|| format!("failed to open file '{}'", path.display()))?;
        let reader = BufReader::new(file);
        import_xml_reader(db, reader, &tz)
    }
}

/// Stream-parse Apple Health XML from any `BufRead` source and insert deduplicated metrics.
pub fn import_xml_reader<R: BufRead>(
    db: &Database,
    reader: R,
    tz: &AppTz,
) -> Result<AppleHealthImportResult> {
    let mut xml = Reader::from_reader(reader);
    xml.config_mut().trim_text(true);

    let mut buf = Vec::with_capacity(8192);
    let mut direct_metrics: Vec<Metric> = Vec::new();
    let mut daily_steps: BTreeMap<NaiveDate, f64> = BTreeMap::new();
    let mut daily_sleep_secs: BTreeMap<NaiveDate, i64> = BTreeMap::new();

    loop {
        match xml.read_event_into(&mut buf) {
            Ok(Event::Empty(ref e)) | Ok(Event::Start(ref e)) => {
                if e.name().as_ref() == b"Record" {
                    handle_record(
                        e,
                        tz,
                        &mut direct_metrics,
                        &mut daily_steps,
                        &mut daily_sleep_secs,
                    )?;
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => bail!(
                "failed to parse Apple Health XML at byte {}: {}",
                xml.error_position(),
                e
            ),
            _ => {}
        }
        buf.clear();
    }

    // Materialize daily-aggregated steps and sleep_hours at local noon (deterministic timestamp for dedup).
    for (date, total_steps) in daily_steps {
        if total_steps > 0.0 {
            let mut m = Metric::new("steps".to_string(), total_steps.round());
            m.timestamp = tz.local_date_to_utc_noon(date);
            m.source = APPLE_HEALTH_SOURCE.to_string();
            direct_metrics.push(m);
        }
    }

    for (date, total_secs) in daily_sleep_secs {
        if total_secs > 0 {
            let hours = ((total_secs as f64 / 3600.0) * 100.0).round() / 100.0;
            let mut m = Metric::new("sleep_hours".to_string(), hours);
            m.timestamp = tz.local_date_to_utc_noon(date);
            m.source = APPLE_HEALTH_SOURCE.to_string();
            direct_metrics.push(m);
        }
    }

    // Track per-type newly inserted counts cleanly by checking each before insert inside transaction.
    // To report accurate `by_type` for newly imported rows, deduplicate against DB and within batch.
    let mut unique_batch: Vec<Metric> = Vec::with_capacity(direct_metrics.len());
    let mut seen_in_batch = std::collections::HashSet::new();
    let mut skipped_in_batch = 0usize;
    for m in direct_metrics {
        let key = (
            m.metric_type.clone(),
            m.timestamp.to_rfc3339(),
            (m.value * 1_000_000.0).round() as i64,
        );
        if seen_in_batch.insert(key) {
            unique_batch.push(m);
        } else {
            skipped_in_batch += 1;
        }
    }

    let mut to_insert = Vec::new();
    let mut skipped_db = 0usize;
    for m in unique_batch {
        if db.metric_exists(&m.metric_type, m.timestamp, m.value, &m.source)? {
            skipped_db += 1;
        } else {
            to_insert.push(m);
        }
    }

    let mut by_type: BTreeMap<String, usize> = BTreeMap::new();
    for m in &to_insert {
        *by_type.entry(m.metric_type.clone()).or_insert(0) += 1;
    }

    let (inserted, skipped_tx) = db.insert_metrics_dedup(&to_insert)?;

    Ok(AppleHealthImportResult {
        imported: inserted,
        skipped_duplicates: skipped_in_batch + skipped_db + skipped_tx,
        by_type,
    })
}

fn handle_record(
    e: &BytesStart<'_>,
    tz: &AppTz,
    direct_metrics: &mut Vec<Metric>,
    daily_steps: &mut BTreeMap<NaiveDate, f64>,
    daily_sleep_secs: &mut BTreeMap<NaiveDate, i64>,
) -> Result<()> {
    let mut rec_type: Option<String> = None;
    let mut unit: Option<String> = None;
    let mut value: Option<String> = None;
    let mut start_date: Option<String> = None;
    let mut end_date: Option<String> = None;

    for attr in e.attributes().flatten() {
        match attr.key.as_ref() {
            b"type" => rec_type = attr.unescape_value().ok().map(|s| s.into_owned()),
            b"unit" => unit = attr.unescape_value().ok().map(|s| s.into_owned()),
            b"value" => value = attr.unescape_value().ok().map(|s| s.into_owned()),
            b"startDate" => start_date = attr.unescape_value().ok().map(|s| s.into_owned()),
            b"endDate" => end_date = attr.unescape_value().ok().map(|s| s.into_owned()),
            _ => {}
        }
    }

    let Some(rec_type) = rec_type else {
        return Ok(());
    };

    match rec_type.as_str() {
        "HKQuantityTypeIdentifierBodyMass" => {
            let (Some(v_str), Some(ts_str)) = (value.as_deref(), start_date.as_deref()) else {
                return Ok(());
            };
            let (Ok(raw_val), Ok(ts)) = (v_str.parse::<f64>(), parse_apple_timestamp(ts_str))
            else {
                return Ok(());
            };
            let kg = match unit.as_deref().map(|u| u.to_lowercase()).as_deref() {
                Some("lb") | Some("lbs") => (raw_val * 0.45359237 * 100.0).round() / 100.0,
                _ => (raw_val * 100.0).round() / 100.0,
            };
            let mut m = Metric::new("weight".to_string(), kg);
            m.timestamp = ts;
            m.source = APPLE_HEALTH_SOURCE.to_string();
            direct_metrics.push(m);
        }
        "HKQuantityTypeIdentifierHeartRate" => {
            let (Some(v_str), Some(ts_str)) = (value.as_deref(), start_date.as_deref()) else {
                return Ok(());
            };
            let (Ok(bpm), Ok(ts)) = (v_str.parse::<f64>(), parse_apple_timestamp(ts_str)) else {
                return Ok(());
            };
            let mut m = Metric::new("heart_rate".to_string(), (bpm * 10.0).round() / 10.0);
            m.timestamp = ts;
            m.source = APPLE_HEALTH_SOURCE.to_string();
            direct_metrics.push(m);
        }
        "HKQuantityTypeIdentifierStepCount" => {
            let (Some(v_str), Some(ts_str)) = (value.as_deref(), start_date.as_deref()) else {
                return Ok(());
            };
            let (Ok(steps), Ok(ts)) = (v_str.parse::<f64>(), parse_apple_timestamp(ts_str)) else {
                return Ok(());
            };
            let local_date = tz.date_of(ts);
            *daily_steps.entry(local_date).or_insert(0.0) += steps;
        }
        "HKCategoryTypeIdentifierSleepAnalysis" => {
            let (Some(v_str), Some(start_str), Some(end_str)) =
                (value.as_deref(), start_date.as_deref(), end_date.as_deref())
            else {
                return Ok(());
            };
            if !is_asleep_value(v_str) {
                return Ok(());
            }
            let (Ok(start_ts), Ok(end_ts)) = (
                parse_apple_timestamp(start_str),
                parse_apple_timestamp(end_str),
            ) else {
                return Ok(());
            };
            let secs = (end_ts - start_ts).num_seconds();
            if secs > 0 {
                // Bucket sleep by wake-up local calendar date
                let wake_date = tz.date_of(end_ts);
                *daily_sleep_secs.entry(wake_date).or_insert(0) += secs;
            }
        }
        _ => {}
    }

    Ok(())
}

fn is_asleep_value(v: &str) -> bool {
    matches!(
        v,
        "HKCategoryValueSleepAnalysisAsleep"
            | "HKCategoryValueSleepAnalysisAsleepUnspecified"
            | "HKCategoryValueSleepAnalysisAsleepCore"
            | "HKCategoryValueSleepAnalysisAsleepDeep"
            | "HKCategoryValueSleepAnalysisAsleepREM"
    )
}

/// Parse Apple Health timestamp format `"2026-11-29 00:30:00 +0800"` (or RFC3339 fallback).
fn parse_apple_timestamp(s: &str) -> Result<DateTime<Utc>> {
    let trimmed = s.trim();
    if let Ok(dt) = DateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M:%S %z") {
        return Ok(dt.with_timezone(&Utc));
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Ok(dt.with_timezone(&Utc));
    }
    bail!("unrecognized Apple Health timestamp: {}", s)
}
