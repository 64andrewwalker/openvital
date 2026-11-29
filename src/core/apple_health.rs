use anyhow::{Context, Result, bail};
use chrono::{DateTime, NaiveDate, Utc};
use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use serde::Serialize;
use std::collections::{BTreeMap, HashSet};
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

struct StepInterval {
    start: DateTime<Utc>,
    end: DateTime<Utc>,
    steps: f64,
    source_name: String,
}

/// Import Apple Health data from either an `export.xml` file or a `.zip` archive
/// containing `apple_health_export/export.xml` (or any `*export.xml`).
///
/// Supported record types:
/// - `HKQuantityTypeIdentifierBodyMass` → `weight` (kg, auto-converts lb/g → kg)
/// - `HKQuantityTypeIdentifierStepCount` → `steps` (aggregated per local day in configured tz)
/// - `HKCategoryTypeIdentifierSleepAnalysis` → `sleep_hours` (unioned asleep intervals per wake local date)
/// - `HKQuantityTypeIdentifierHeartRate` → `heart_rate` (bpm)
///
/// Deduplication & overlap policy:
/// - Raw XML samples are deduplicated intra-file by `(sourceName, device, type, startDate, endDate, value, unit)`.
/// - Overlapping asleep intervals across sources/stages (e.g. `Asleep` + `AsleepCore`) are unioned
///   so identical sleep periods are never double-counted.
/// - Overlapping step intervals across different sources prefer Apple Watch sources over phone/other
///   sources to avoid double-counting simultaneous Watch + iPhone step samples.
/// - Daily aggregated metrics (`steps`, `sleep_hours`) use idempotent snapshot replacement keyed by
///   `(source = 'apple_health', type, local_date)` so refreshed exports update the daily total cleanly.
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

/// Stream-parse Apple Health XML from any `BufRead` source and atomically insert/upsert metrics.
pub fn import_xml_reader<R: BufRead>(
    db: &Database,
    reader: R,
    tz: &AppTz,
) -> Result<AppleHealthImportResult> {
    let mut xml = Reader::from_reader(reader);
    xml.config_mut().trim_text(true);
    xml.config_mut().check_end_names = true;

    let mut buf = Vec::with_capacity(8192);
    let mut saw_health_data_start = false;
    let mut saw_health_data_end = false;

    let mut seen_raw: HashSet<(String, String, String, String, String, String, String)> =
        HashSet::new();
    let mut skipped_in_batch = 0usize;

    let mut direct_metrics: Vec<Metric> = Vec::new();
    let mut step_intervals_by_day: BTreeMap<NaiveDate, Vec<StepInterval>> = BTreeMap::new();
    let mut sleep_intervals: Vec<(DateTime<Utc>, DateTime<Utc>)> = Vec::new();

    loop {
        match xml.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => match e.name().as_ref() {
                b"HealthData" => saw_health_data_start = true,
                b"Record" => handle_record(
                    e,
                    tz,
                    &mut seen_raw,
                    &mut skipped_in_batch,
                    &mut direct_metrics,
                    &mut step_intervals_by_day,
                    &mut sleep_intervals,
                )?,
                _ => {}
            },
            Ok(Event::Empty(ref e)) => match e.name().as_ref() {
                b"HealthData" => {
                    saw_health_data_start = true;
                    saw_health_data_end = true;
                }
                b"Record" => handle_record(
                    e,
                    tz,
                    &mut seen_raw,
                    &mut skipped_in_batch,
                    &mut direct_metrics,
                    &mut step_intervals_by_day,
                    &mut sleep_intervals,
                )?,
                _ => {}
            },
            Ok(Event::End(ref e)) => {
                if e.name().as_ref() == b"HealthData" {
                    saw_health_data_end = true;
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

    if !saw_health_data_start || !saw_health_data_end {
        bail!(
            "truncated or incomplete Apple Health XML: missing closing </HealthData> root element"
        );
    }

    // Aggregate daily steps with multi-source partial-overlap prorating (Watch > Phone/other).
    // Include explicit 0-step dates that appeared in the export so refreshed exports replace stale totals.
    let mut daily_snapshots: Vec<(NaiveDate, Metric)> = Vec::new();
    for (date, intervals) in step_intervals_by_day {
        let total_steps = aggregate_step_intervals(intervals);
        if total_steps >= 0.0 && total_steps.is_finite() {
            let mut m = Metric::new("steps".to_string(), total_steps.round());
            m.timestamp = tz.local_date_to_utc_noon(date);
            m.source = APPLE_HEALTH_SOURCE.to_string();
            daily_snapshots.push((date, m));
        }
    }

    // Union overlapping asleep intervals globally, then bucket by wake-up local date.
    let merged_sleep = merge_intervals(sleep_intervals);
    let mut daily_sleep_secs: BTreeMap<NaiveDate, i64> = BTreeMap::new();
    for (start_ts, end_ts) in merged_sleep {
        let secs = (end_ts - start_ts).num_seconds();
        if secs > 0 {
            let wake_date = tz.date_of(end_ts);
            *daily_sleep_secs.entry(wake_date).or_insert(0) += secs;
        }
    }
    for (date, total_secs) in daily_sleep_secs {
        if total_secs > 0 {
            let hours = ((total_secs as f64 / 3600.0) * 100.0).round() / 100.0;
            let mut m = Metric::new("sleep_hours".to_string(), hours);
            m.timestamp = tz.local_date_to_utc_noon(date);
            m.source = APPLE_HEALTH_SOURCE.to_string();
            daily_snapshots.push((date, m));
        }
    }

    // Atomically insert direct samples and upsert/replace daily snapshots in one transaction.
    let (imported, skipped_db, by_type) =
        db.import_apple_health_atomic(&direct_metrics, &daily_snapshots, tz)?;

    Ok(AppleHealthImportResult {
        imported,
        skipped_duplicates: skipped_in_batch + skipped_db,
        by_type,
    })
}

fn source_priority(source_name: &str) -> u8 {
    let lower = source_name.to_lowercase();
    if lower.contains("watch") {
        2
    } else if !lower.is_empty() {
        1
    } else {
        0
    }
}

/// Sum step intervals on a single day, prorating lower-priority intervals from different sources
/// by their non-overlapping duration ratio `(total_secs - overlap_secs) / total_secs` when
/// partially covered by a higher-priority source (e.g. Apple Watch vs iPhone), and dropping them
/// completely only when 100% covered.
fn aggregate_step_intervals(mut intervals: Vec<StepInterval>) -> f64 {
    intervals.sort_by(|a, b| {
        source_priority(&b.source_name)
            .cmp(&source_priority(&a.source_name))
            .then_with(|| a.start.cmp(&b.start))
            .then_with(|| a.end.cmp(&b.end))
    });

    let mut accepted: Vec<StepInterval> = Vec::with_capacity(intervals.len());
    let mut total = 0.0;

    for iv in intervals {
        let overlapping: Vec<(DateTime<Utc>, DateTime<Utc>)> = accepted
            .iter()
            .filter(|existing| {
                existing.source_name != iv.source_name
                    && existing.start < iv.end
                    && iv.start < existing.end
            })
            .map(|existing| (existing.start.max(iv.start), existing.end.min(iv.end)))
            .collect();

        if overlapping.is_empty() {
            total += iv.steps;
            accepted.push(iv);
            continue;
        }

        let total_ms = (iv.end - iv.start).num_milliseconds();
        if total_ms <= 0 {
            continue;
        }

        let merged_overlap = merge_intervals(overlapping);
        let overlap_ms: i64 = merged_overlap
            .iter()
            .map(|(s, e)| (*e - *s).num_milliseconds().max(0))
            .sum();
        let non_overlap_ratio =
            ((total_ms - overlap_ms).max(0) as f64 / total_ms as f64).clamp(0.0, 1.0);

        if non_overlap_ratio > 0.0 {
            let prorated = iv.steps * non_overlap_ratio;
            total += prorated;
            // Record the remaining uncovered sub-intervals so even lower-priority sources
            // cannot double-count them.
            let mut cursor = iv.start;
            for (os, oe) in merged_overlap {
                if os > cursor {
                    accepted.push(StepInterval {
                        start: cursor,
                        end: os,
                        steps: 0.0,
                        source_name: iv.source_name.clone(),
                    });
                }
                cursor = cursor.max(oe);
            }
            if cursor < iv.end {
                accepted.push(StepInterval {
                    start: cursor,
                    end: iv.end,
                    steps: 0.0,
                    source_name: iv.source_name.clone(),
                });
            }
        }
    }
    total
}

/// Merge overlapping or adjacent `[start, end]` intervals into disjoint intervals (set union).
fn merge_intervals(
    mut intervals: Vec<(DateTime<Utc>, DateTime<Utc>)>,
) -> Vec<(DateTime<Utc>, DateTime<Utc>)> {
    if intervals.is_empty() {
        return intervals;
    }
    intervals.sort_by_key(|&(start, end)| (start, end));
    let mut merged: Vec<(DateTime<Utc>, DateTime<Utc>)> = Vec::with_capacity(intervals.len());
    for (start, end) in intervals {
        if end <= start {
            continue;
        }
        if let Some(last) = merged.last_mut()
            && start <= last.1
        {
            if end > last.1 {
                last.1 = end;
            }
            continue;
        }
        merged.push((start, end));
    }
    merged
}

#[allow(clippy::too_many_arguments)]
fn handle_record(
    e: &BytesStart<'_>,
    tz: &AppTz,
    seen_raw: &mut HashSet<(String, String, String, String, String, String, String)>,
    skipped_in_batch: &mut usize,
    direct_metrics: &mut Vec<Metric>,
    step_intervals_by_day: &mut BTreeMap<NaiveDate, Vec<StepInterval>>,
    sleep_intervals: &mut Vec<(DateTime<Utc>, DateTime<Utc>)>,
) -> Result<()> {
    let mut rec_type: Option<String> = None;
    let mut unit: Option<String> = None;
    let mut value: Option<String> = None;
    let mut start_date: Option<String> = None;
    let mut end_date: Option<String> = None;
    let mut source_name: Option<String> = None;
    let mut device: Option<String> = None;

    for attr in e.attributes().flatten() {
        match attr.key.as_ref() {
            b"type" => rec_type = attr.unescape_value().ok().map(|s| s.into_owned()),
            b"unit" => unit = attr.unescape_value().ok().map(|s| s.into_owned()),
            b"value" => value = attr.unescape_value().ok().map(|s| s.into_owned()),
            b"startDate" => start_date = attr.unescape_value().ok().map(|s| s.into_owned()),
            b"endDate" => end_date = attr.unescape_value().ok().map(|s| s.into_owned()),
            b"sourceName" => source_name = attr.unescape_value().ok().map(|s| s.into_owned()),
            b"device" => device = attr.unescape_value().ok().map(|s| s.into_owned()),
            _ => {}
        }
    }

    let Some(rec_type) = rec_type else {
        return Ok(());
    };

    if !matches!(
        rec_type.as_str(),
        "HKQuantityTypeIdentifierBodyMass"
            | "HKQuantityTypeIdentifierHeartRate"
            | "HKQuantityTypeIdentifierStepCount"
            | "HKCategoryTypeIdentifierSleepAnalysis"
    ) {
        return Ok(());
    }

    // Intra-file raw sample deduplication keyed by (sourceName, device, type, startDate, endDate, value, unit).
    let raw_key = (
        source_name.clone().unwrap_or_default(),
        device.clone().unwrap_or_default(),
        rec_type.clone(),
        start_date.clone().unwrap_or_default(),
        end_date.clone().unwrap_or_default(),
        value.clone().unwrap_or_default(),
        unit.clone().unwrap_or_default(),
    );
    if !seen_raw.insert(raw_key) {
        *skipped_in_batch += 1;
        return Ok(());
    }

    let meta_note = build_source_metadata_note(source_name.as_deref(), device.as_deref());

    match rec_type.as_str() {
        "HKQuantityTypeIdentifierBodyMass" => {
            let (Some(v_str), Some(ts_str)) = (value.as_deref(), start_date.as_deref()) else {
                return Ok(());
            };
            let raw_val = parse_finite_positive(v_str, "BodyMass")?;
            let ts = parse_apple_timestamp(ts_str)?;
            let kg = match unit.as_deref().map(|u| u.trim().to_lowercase()).as_deref() {
                None | Some("") | Some("kg") => (raw_val * 100.0).round() / 100.0,
                Some("lb") | Some("lbs") => (raw_val * 0.45359237 * 100.0).round() / 100.0,
                Some("g") => ((raw_val / 1000.0) * 100.0).round() / 100.0,
                Some(other) => bail!("unsupported BodyMass unit '{}' in Apple Health XML", other),
            };
            if !kg.is_finite() || kg <= 0.0 {
                bail!("BodyMass value '{}' produced non-finite weight", v_str);
            }
            let mut m = Metric::new("weight".to_string(), kg);
            m.timestamp = ts;
            m.source = APPLE_HEALTH_SOURCE.to_string();
            m.note = meta_note;
            direct_metrics.push(m);
        }
        "HKQuantityTypeIdentifierHeartRate" => {
            let (Some(v_str), Some(ts_str)) = (value.as_deref(), start_date.as_deref()) else {
                return Ok(());
            };
            let bpm = parse_finite_positive(v_str, "HeartRate")?;
            let ts = parse_apple_timestamp(ts_str)?;
            match unit.as_deref().map(|u| u.trim().to_lowercase()).as_deref() {
                None | Some("") | Some("count/min") | Some("bpm") => {}
                Some(other) => bail!("unsupported HeartRate unit '{}' in Apple Health XML", other),
            }
            let rounded = (bpm * 10.0).round() / 10.0;
            if !rounded.is_finite() {
                bail!("HeartRate value '{}' overflowed", v_str);
            }
            let mut m = Metric::new("heart_rate".to_string(), rounded);
            m.timestamp = ts;
            m.source = APPLE_HEALTH_SOURCE.to_string();
            m.note = meta_note;
            direct_metrics.push(m);
        }
        "HKQuantityTypeIdentifierStepCount" => {
            let (Some(v_str), Some(start_str)) = (value.as_deref(), start_date.as_deref()) else {
                return Ok(());
            };
            let steps = parse_finite_non_negative(v_str, "StepCount")?;
            match unit.as_deref().map(|u| u.trim().to_lowercase()).as_deref() {
                None | Some("") | Some("count") | Some("steps") => {}
                Some(other) => bail!("unsupported StepCount unit '{}' in Apple Health XML", other),
            }
            let start_ts = parse_apple_timestamp(start_str)?;
            let end_ts = match end_date.as_deref() {
                Some(es) => parse_apple_timestamp(es)?.max(start_ts),
                None => start_ts,
            };
            let local_date = tz.date_of(start_ts);
            step_intervals_by_day
                .entry(local_date)
                .or_default()
                .push(StepInterval {
                    start: start_ts,
                    end: end_ts,
                    steps,
                    source_name: source_name.unwrap_or_default(),
                });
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
            let start_ts = parse_apple_timestamp(start_str)?;
            let end_ts = parse_apple_timestamp(end_str)?;
            if end_ts > start_ts {
                sleep_intervals.push((start_ts, end_ts));
            }
        }
        _ => {}
    }

    Ok(())
}

fn build_source_metadata_note(source_name: Option<&str>, device: Option<&str>) -> Option<String> {
    let src = source_name.map(str::trim).filter(|s| !s.is_empty());
    let dev = device.map(str::trim).filter(|s| !s.is_empty());
    match (src, dev) {
        (Some(s), Some(d)) => Some(format!("{s} | {d}")),
        (Some(s), None) => Some(s.to_string()),
        (None, Some(d)) => Some(d.to_string()),
        (None, None) => None,
    }
}

fn parse_finite_positive(raw: &str, field: &str) -> Result<f64> {
    let val: f64 = raw
        .trim()
        .parse()
        .with_context(|| format!("invalid numeric value '{}' for {}", raw, field))?;
    if !val.is_finite() || val <= 0.0 || !(val * 100.0).is_finite() {
        bail!(
            "invalid non-finite or non-positive value '{}' for {}",
            raw,
            field
        );
    }
    Ok(val)
}

fn parse_finite_non_negative(raw: &str, field: &str) -> Result<f64> {
    let val: f64 = raw
        .trim()
        .parse()
        .with_context(|| format!("invalid numeric value '{}' for {}", raw, field))?;
    if !val.is_finite() || val < 0.0 || !(val * 100.0).is_finite() {
        bail!(
            "invalid non-finite or negative value '{}' for {}",
            raw,
            field
        );
    }
    Ok(val)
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
