use anyhow::Result;
use chrono::{DateTime, NaiveDate, Utc};
use rusqlite::{OptionalExtension, params};
use std::collections::{BTreeMap, BTreeSet};

use crate::core::tz::{AppTz, padded_utc_bounds, validate_supported_date};
use crate::models::metric::{Category, Metric};

use super::Database;

/// Result of deleting a metric row with optional atomic medication stock reconciliation.
pub struct DeletedMetricReconcile {
    pub metric: Metric,
    pub restored_stock: Option<(String, i64)>,
}

struct MedCourseCandidate {
    id: String,
    name: String,
    started_at: String,
    stopped_at: Option<String>,
    stock: Option<i64>,
}

struct MetricRow {
    id: String,
    timestamp: String,
    category: String,
    metric_type: String,
    value: f64,
    unit: String,
    note: Option<String>,
    tags: Option<String>,
    source: String,
}

fn row_to_metric(r: MetricRow) -> Result<Metric> {
    let tags: Vec<String> = match r.tags {
        Some(ref t) => serde_json::from_str(t).unwrap_or_default(),
        None => Vec::new(),
    };
    let timestamp: DateTime<Utc> = DateTime::parse_from_rfc3339(&r.timestamp)?.with_timezone(&Utc);
    let category = match r.category.as_str() {
        "body" => Category::Body,
        "exercise" => Category::Exercise,
        "sleep" => Category::Sleep,
        "nutrition" => Category::Nutrition,
        "pain" => Category::Pain,
        "habit" => Category::Habit,
        "medication" => Category::Medication,
        _ => Category::Custom,
    };
    Ok(Metric {
        id: r.id,
        timestamp,
        category,
        metric_type: r.metric_type,
        value: r.value,
        unit: r.unit,
        note: r.note,
        tags,
        source: r.source,
    })
}

impl Database {
    pub fn insert_metric(&self, m: &Metric) -> Result<()> {
        let tags_json = if m.tags.is_empty() {
            None
        } else {
            Some(serde_json::to_string(&m.tags)?)
        };
        self.conn.execute(
            "INSERT INTO metrics (id, timestamp, category, type, value, unit, note, tags, source)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                m.id,
                m.timestamp.to_rfc3339(),
                m.category.to_string(),
                m.metric_type,
                m.value,
                m.unit,
                m.note,
                tags_json,
                m.source,
            ],
        )?;
        Ok(())
    }

    pub fn query_by_type(&self, metric_type: &str, limit: Option<u32>) -> Result<Vec<Metric>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, timestamp, category, type, value, unit, note, tags, source
             FROM metrics WHERE type = ?1 ORDER BY timestamp DESC LIMIT ?2",
        )?;
        let limit = limit.unwrap_or(1) as i64;
        let rows = stmt.query_map(params![metric_type, limit], |row| {
            Ok(MetricRow {
                id: row.get(0)?,
                timestamp: row.get(1)?,
                category: row.get(2)?,
                metric_type: row.get(3)?,
                value: row.get(4)?,
                unit: row.get(5)?,
                note: row.get(6)?,
                tags: row.get(7)?,
                source: row.get(8)?,
            })
        })?;

        let mut metrics = Vec::new();
        for row in rows {
            let r = row?;
            metrics.push(row_to_metric(r)?);
        }
        Ok(metrics)
    }

    /// Query metrics by type, ordered ascending by timestamp (oldest first).
    pub fn query_by_type_asc(&self, metric_type: &str, limit: Option<u32>) -> Result<Vec<Metric>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, timestamp, category, type, value, unit, note, tags, source
             FROM metrics WHERE type = ?1 ORDER BY timestamp ASC LIMIT ?2",
        )?;
        let limit = limit.unwrap_or(10000) as i64;
        let rows = stmt.query_map(params![metric_type, limit], |row| {
            Ok(MetricRow {
                id: row.get(0)?,
                timestamp: row.get(1)?,
                category: row.get(2)?,
                metric_type: row.get(3)?,
                value: row.get(4)?,
                unit: row.get(5)?,
                note: row.get(6)?,
                tags: row.get(7)?,
                source: row.get(8)?,
            })
        })?;

        let mut metrics = Vec::new();
        for row in rows {
            let r = row?;
            metrics.push(row_to_metric(r)?);
        }
        Ok(metrics)
    }

    pub fn query_by_date(&self, date: NaiveDate) -> Result<Vec<Metric>> {
        let start = format!("{}T00:00:00", date);
        let end = format!("{}T23:59:59", date);
        self.query_by_range_str(&start, &end)
    }

    /// Query metrics within a date range (inclusive).
    pub fn query_by_date_range(&self, from: NaiveDate, to: NaiveDate) -> Result<Vec<Metric>> {
        let start = format!("{}T00:00:00", from);
        let end = format!("{}T23:59:59", to);
        self.query_by_range_str(&start, &end)
    }

    fn query_by_range_str(&self, start: &str, end: &str) -> Result<Vec<Metric>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, timestamp, category, type, value, unit, note, tags, source
             FROM metrics WHERE timestamp >= ?1 AND timestamp <= ?2 ORDER BY timestamp",
        )?;
        let rows = stmt.query_map(params![start, end], |row| {
            Ok(MetricRow {
                id: row.get(0)?,
                timestamp: row.get(1)?,
                category: row.get(2)?,
                metric_type: row.get(3)?,
                value: row.get(4)?,
                unit: row.get(5)?,
                note: row.get(6)?,
                tags: row.get(7)?,
                source: row.get(8)?,
            })
        })?;

        let mut metrics = Vec::new();
        for row in rows {
            let r = row?;
            metrics.push(row_to_metric(r)?);
        }
        Ok(metrics)
    }

    /// Query all entries (ascending), optionally filtered by type and date range.
    pub fn query_all(
        &self,
        metric_type: Option<&str>,
        from: Option<NaiveDate>,
        to: Option<NaiveDate>,
    ) -> Result<Vec<Metric>> {
        let from_str = from.map(|d| format!("{}T00:00:00", d)).unwrap_or_default();
        let to_str = to
            .map(|d| format!("{}T23:59:59", d))
            .unwrap_or_else(|| "9999-12-31T23:59:59".to_string());

        let sql = if let Some(t) = metric_type {
            let mut stmt = self.conn.prepare(
                "SELECT id, timestamp, category, type, value, unit, note, tags, source
                 FROM metrics WHERE type = ?1 AND timestamp >= ?2 AND timestamp <= ?3
                 ORDER BY timestamp ASC",
            )?;
            let rows = stmt.query_map(params![t, from_str, to_str], |row| {
                Ok(MetricRow {
                    id: row.get(0)?,
                    timestamp: row.get(1)?,
                    category: row.get(2)?,
                    metric_type: row.get(3)?,
                    value: row.get(4)?,
                    unit: row.get(5)?,
                    note: row.get(6)?,
                    tags: row.get(7)?,
                    source: row.get(8)?,
                })
            })?;
            let mut metrics = Vec::new();
            for row in rows {
                metrics.push(row_to_metric(row?)?);
            }
            return Ok(metrics);
        } else {
            "SELECT id, timestamp, category, type, value, unit, note, tags, source
             FROM metrics WHERE timestamp >= ?1 AND timestamp <= ?2
             ORDER BY timestamp ASC"
        };

        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(params![from_str, to_str], |row| {
            Ok(MetricRow {
                id: row.get(0)?,
                timestamp: row.get(1)?,
                category: row.get(2)?,
                metric_type: row.get(3)?,
                value: row.get(4)?,
                unit: row.get(5)?,
                note: row.get(6)?,
                tags: row.get(7)?,
                source: row.get(8)?,
            })
        })?;

        let mut metrics = Vec::new();
        for row in rows {
            metrics.push(row_to_metric(row?)?);
        }
        Ok(metrics)
    }

    /// Get distinct dates that have any entries, within a range, ordered descending.
    pub fn distinct_entry_dates(&self, from: NaiveDate, to: NaiveDate) -> Result<Vec<String>> {
        let start = format!("{}T00:00:00", from);
        let end = format!("{}T23:59:59", to);
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT date(timestamp) as d FROM metrics
             WHERE timestamp >= ?1 AND timestamp <= ?2 ORDER BY d DESC",
        )?;
        let rows = stmt.query_map(params![start, end], |row| row.get::<_, String>(0))?;
        let mut dates = Vec::new();
        for row in rows {
            dates.push(row?);
        }
        Ok(dates)
    }

    /// Get distinct metric types that have entries, ordered alphabetically.
    pub fn distinct_metric_types(&self) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT DISTINCT type FROM metrics ORDER BY type ASC")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut types = Vec::new();
        for row in rows {
            types.push(row?);
        }
        Ok(types)
    }

    /// Query metrics on a specific local calendar date in `tz`, sorted ascending by timestamp.
    pub fn query_by_date_in_tz(&self, date: NaiveDate, tz: &AppTz) -> Result<Vec<Metric>> {
        self.query_by_date_range_in_tz(date, date, tz)
    }

    /// Query metrics within an inclusive local calendar date range `[from, to]` in `tz`,
    /// sorted ascending by timestamp.
    pub fn query_by_date_range_in_tz(
        &self,
        from: NaiveDate,
        to: NaiveDate,
        tz: &AppTz,
    ) -> Result<Vec<Metric>> {
        let (start, end_excl) = padded_utc_bounds(Some(from), Some(to))?;
        let mut stmt = self.conn.prepare(
            "SELECT id, timestamp, category, type, value, unit, note, tags, source
             FROM metrics WHERE timestamp >= ?1 AND timestamp < ?2 ORDER BY timestamp ASC",
        )?;
        let rows = stmt.query_map(params![start, end_excl], |row| {
            Ok(MetricRow {
                id: row.get(0)?,
                timestamp: row.get(1)?,
                category: row.get(2)?,
                metric_type: row.get(3)?,
                value: row.get(4)?,
                unit: row.get(5)?,
                note: row.get(6)?,
                tags: row.get(7)?,
                source: row.get(8)?,
            })
        })?;

        let mut metrics = Vec::new();
        for row in rows {
            let m = row_to_metric(row?)?;
            let local_date = tz.date_of(m.timestamp);
            if local_date >= from && local_date <= to {
                metrics.push(m);
            }
        }
        metrics.sort_by_key(|m| m.timestamp);
        Ok(metrics)
    }

    /// Query all metrics (ascending), optionally filtered by type and inclusive local date range in `tz`.
    pub fn query_all_in_tz(
        &self,
        metric_type: Option<&str>,
        from: Option<NaiveDate>,
        to: Option<NaiveDate>,
        tz: &AppTz,
    ) -> Result<Vec<Metric>> {
        let (from_str, to_str) = padded_utc_bounds(from, to)?;

        let mut metrics = Vec::new();
        if let Some(t) = metric_type {
            let mut stmt = self.conn.prepare(
                "SELECT id, timestamp, category, type, value, unit, note, tags, source
                 FROM metrics WHERE type = ?1 AND timestamp >= ?2 AND timestamp < ?3
                 ORDER BY timestamp ASC",
            )?;
            let rows = stmt.query_map(params![t, from_str, to_str], |row| {
                Ok(MetricRow {
                    id: row.get(0)?,
                    timestamp: row.get(1)?,
                    category: row.get(2)?,
                    metric_type: row.get(3)?,
                    value: row.get(4)?,
                    unit: row.get(5)?,
                    note: row.get(6)?,
                    tags: row.get(7)?,
                    source: row.get(8)?,
                })
            })?;
            for row in rows {
                let m = row_to_metric(row?)?;
                let local_date = tz.date_of(m.timestamp);
                if from.is_none_or(|f| local_date >= f) && to.is_none_or(|t| local_date <= t) {
                    metrics.push(m);
                }
            }
        } else {
            let mut stmt = self.conn.prepare(
                "SELECT id, timestamp, category, type, value, unit, note, tags, source
                 FROM metrics WHERE timestamp >= ?1 AND timestamp < ?2
                 ORDER BY timestamp ASC",
            )?;
            let rows = stmt.query_map(params![from_str, to_str], |row| {
                Ok(MetricRow {
                    id: row.get(0)?,
                    timestamp: row.get(1)?,
                    category: row.get(2)?,
                    metric_type: row.get(3)?,
                    value: row.get(4)?,
                    unit: row.get(5)?,
                    note: row.get(6)?,
                    tags: row.get(7)?,
                    source: row.get(8)?,
                })
            })?;
            for row in rows {
                let m = row_to_metric(row?)?;
                let local_date = tz.date_of(m.timestamp);
                if from.is_none_or(|f| local_date >= f) && to.is_none_or(|t| local_date <= t) {
                    metrics.push(m);
                }
            }
        }
        metrics.sort_by_key(|m| m.timestamp);
        Ok(metrics)
    }

    /// Get distinct local calendar dates (in `tz`) that have any metric entries within `[from, to]`,
    /// ordered descending.
    pub fn distinct_entry_dates_in_tz(
        &self,
        from: NaiveDate,
        to: NaiveDate,
        tz: &AppTz,
    ) -> Result<Vec<NaiveDate>> {
        let entries = self.query_by_date_range_in_tz(from, to, tz)?;
        let set: BTreeSet<NaiveDate> = entries.iter().map(|m| tz.date_of(m.timestamp)).collect();
        Ok(set.into_iter().rev().collect())
    }

    /// Fetch a single metric entry by ID.
    pub fn get_metric_by_id(&self, id: &str) -> Result<Option<Metric>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, timestamp, category, type, value, unit, note, tags, source
             FROM metrics WHERE id = ?1",
        )?;
        let mut rows = stmt.query_map(params![id], |row| {
            Ok(MetricRow {
                id: row.get(0)?,
                timestamp: row.get(1)?,
                category: row.get(2)?,
                metric_type: row.get(3)?,
                value: row.get(4)?,
                unit: row.get(5)?,
                note: row.get(6)?,
                tags: row.get(7)?,
                source: row.get(8)?,
            })
        })?;
        match rows.next() {
            Some(row) => Ok(Some(row_to_metric(row?)?)),
            None => Ok(None),
        }
    }

    /// Update an existing metric entry by ID.
    pub fn update_metric(&self, m: &Metric) -> Result<bool> {
        let tags_json = if m.tags.is_empty() {
            None
        } else {
            Some(serde_json::to_string(&m.tags)?)
        };
        let count = self.conn.execute(
            "UPDATE metrics
             SET timestamp = ?1, value = ?2, note = ?3, tags = ?4
             WHERE id = ?5",
            params![m.timestamp.to_rfc3339(), m.value, m.note, tags_json, m.id],
        )?;
        Ok(count > 0)
    }

    /// Delete a single metric entry by ID.
    pub fn delete_metric(&self, id: &str) -> Result<bool> {
        let count = self
            .conn
            .execute("DELETE FROM metrics WHERE id = ?1", params![id])?;
        Ok(count > 0)
    }

    /// Atomically delete a metric by ID and, when it is a medication dose (`category = 'medication'`),
    /// reconcile stock (+1) on the matching stock-tracked medication inside the same transaction.
    pub fn delete_metric_reconcile_stock(
        &self,
        id: &str,
    ) -> Result<Option<DeletedMetricReconcile>> {
        self.with_immediate_tx(|conn| {
            let existing: Option<MetricRow> = conn
                .query_row(
                    "SELECT id, timestamp, category, type, value, unit, note, tags, source
                     FROM metrics WHERE id = ?1",
                    params![id],
                    |row| {
                        Ok(MetricRow {
                            id: row.get(0)?,
                            timestamp: row.get(1)?,
                            category: row.get(2)?,
                            metric_type: row.get(3)?,
                            value: row.get(4)?,
                            unit: row.get(5)?,
                            note: row.get(6)?,
                            tags: row.get(7)?,
                            source: row.get(8)?,
                        })
                    },
                )
                .optional()?;

            let Some(row) = existing else {
                return Ok(None);
            };
            let metric = row_to_metric(row)?;

            conn.execute("DELETE FROM metrics WHERE id = ?1", params![id])?;

            let mut restored_stock = None;
            if metric.category == Category::Medication {
                let mut stmt = conn.prepare(
                    "SELECT id, name, started_at, stopped_at, stock
                     FROM medications
                     WHERE name = ?1
                     ORDER BY active DESC, created_at DESC",
                )?;
                let candidates: Vec<MedCourseCandidate> = stmt
                    .query_map(params![&metric.metric_type], |r| {
                        Ok(MedCourseCandidate {
                            id: r.get(0)?,
                            name: r.get(1)?,
                            started_at: r.get(2)?,
                            stopped_at: r.get(3)?,
                            stock: r.get(4)?,
                        })
                    })?
                    .collect::<std::result::Result<Vec<_>, _>>()?;

                // Prefer the course whose lifetime covers the dose timestamp; fall back to latest/active.
                let matched = candidates
                    .iter()
                    .find(|c| {
                        let start_ok = DateTime::parse_from_rfc3339(&c.started_at)
                            .map(|dt| metric.timestamp >= dt.with_timezone(&Utc))
                            .unwrap_or(true);
                        let stop_ok = match &c.stopped_at {
                            Some(s) => DateTime::parse_from_rfc3339(s)
                                .map(|dt| metric.timestamp <= dt.with_timezone(&Utc))
                                .unwrap_or(true),
                            None => true,
                        };
                        start_ok && stop_ok
                    })
                    .or_else(|| candidates.first());

                if let Some(c) = matched
                    && c.stock.is_some()
                {
                    let new_stock: Option<i64> = conn
                        .query_row(
                            "UPDATE medications SET stock = stock + 1 WHERE id = ?1 AND stock IS NOT NULL RETURNING stock",
                            params![&c.id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if let Some(stock) = new_stock {
                        restored_stock = Some((c.name.clone(), stock));
                    }
                }
            }

            Ok(Some(DeletedMetricReconcile {
                metric,
                restored_stock,
            }))
        })
    }

    /// Find IDs of metrics whose local date (in `tz`) is strictly before `before`.
    fn metric_ids_before(&self, before: NaiveDate, tz: &AppTz) -> Result<Vec<String>> {
        validate_supported_date(before)?;
        let (_, upper_bound) = padded_utc_bounds(None, Some(before))?;
        let mut stmt = self
            .conn
            .prepare("SELECT id, timestamp FROM metrics WHERE timestamp < ?1")?;
        let rows = stmt.query_map(params![upper_bound], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut ids = Vec::new();
        for row in rows {
            let (id, ts_str) = row?;
            if let Ok(dt) = DateTime::parse_from_rfc3339(&ts_str)
                && tz.date_of(dt.with_timezone(&Utc)) < before
            {
                ids.push(id);
            }
        }
        Ok(ids)
    }

    /// Count metrics strictly before `before` (local calendar date in `tz`).
    pub fn count_metrics_before(&self, before: NaiveDate, tz: &AppTz) -> Result<usize> {
        Ok(self.metric_ids_before(before, tz)?.len())
    }

    /// Delete metrics strictly before `before` (local calendar date in `tz`).
    pub fn delete_metrics_before(&self, before: NaiveDate, tz: &AppTz) -> Result<usize> {
        let ids = self.metric_ids_before(before, tz)?;
        let tx = self.conn.unchecked_transaction()?;
        let mut deleted = 0usize;
        {
            let mut stmt = tx.prepare("DELETE FROM metrics WHERE id = ?1")?;
            for id in &ids {
                deleted += stmt.execute(params![id])?;
            }
        }
        tx.commit()?;
        Ok(deleted)
    }

    /// Check whether an equivalent metric already exists (used for deduplicated imports).
    pub fn metric_exists(
        &self,
        metric_type: &str,
        timestamp: DateTime<Utc>,
        value: f64,
        source: &str,
    ) -> Result<bool> {
        let ts_rfc = timestamp.to_rfc3339();
        let mut stmt = self.conn.prepare(
            "SELECT 1 FROM metrics
             WHERE type = ?1 AND timestamp = ?2 AND ABS(value - ?3) < 1e-6 AND source = ?4
             LIMIT 1",
        )?;
        let exists = stmt.exists(params![metric_type, ts_rfc, value, source])?;
        Ok(exists)
    }

    /// Insert a batch of metrics in a single transaction, skipping exact duplicates
    /// (same type, timestamp, value, source). Returns (inserted, skipped).
    pub fn insert_metrics_dedup(&self, metrics: &[Metric]) -> Result<(usize, usize)> {
        let tx = self.conn.unchecked_transaction()?;
        let mut inserted = 0usize;
        let mut skipped = 0usize;
        {
            let mut check_stmt = tx.prepare(
                "SELECT 1 FROM metrics
                 WHERE type = ?1 AND timestamp = ?2 AND ABS(value - ?3) < 1e-6 AND source = ?4
                 LIMIT 1",
            )?;
            let mut insert_stmt = tx.prepare(
                "INSERT INTO metrics (id, timestamp, category, type, value, unit, note, tags, source)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )?;
            for m in metrics {
                let ts_rfc = m.timestamp.to_rfc3339();
                if check_stmt.exists(params![&m.metric_type, &ts_rfc, m.value, &m.source])? {
                    skipped += 1;
                    continue;
                }
                let tags_json = if m.tags.is_empty() {
                    None
                } else {
                    Some(serde_json::to_string(&m.tags)?)
                };
                insert_stmt.execute(params![
                    m.id,
                    ts_rfc,
                    m.category.to_string(),
                    m.metric_type,
                    m.value,
                    m.unit,
                    m.note,
                    tags_json,
                    m.source,
                ])?;
                inserted += 1;
            }
        }
        tx.commit()?;
        Ok((inserted, skipped))
    }

    /// Atomically import Apple Health direct samples (deduplicated by type, timestamp, value, source, note)
    /// and daily aggregated snapshots (upserted/replaced by `(source, type, local_date)` in `tz`).
    ///
    /// Returns `(inserted_or_updated, skipped_duplicates, by_type)`.
    pub fn import_apple_health_atomic(
        &self,
        direct_metrics: &[Metric],
        daily_snapshots: &[(NaiveDate, Metric)],
        tz: &AppTz,
    ) -> Result<(usize, usize, BTreeMap<String, usize>)> {
        self.with_immediate_tx(|conn| {
            let mut imported = 0usize;
            let mut skipped = 0usize;
            let mut by_type: BTreeMap<String, usize> = BTreeMap::new();

            {
                let mut check_direct = conn.prepare(
                    "SELECT 1 FROM metrics
                     WHERE type = ?1
                       AND timestamp = ?2
                       AND ABS(value - ?3) < 1e-6
                       AND source = ?4
                       AND COALESCE(note, '') = COALESCE(?5, '')
                     LIMIT 1",
                )?;
                let mut insert_stmt = conn.prepare(
                    "INSERT INTO metrics (id, timestamp, category, type, value, unit, note, tags, source)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                )?;

                for m in direct_metrics {
                    let ts_rfc = m.timestamp.to_rfc3339();
                    if check_direct.exists(params![
                        &m.metric_type,
                        &ts_rfc,
                        m.value,
                        &m.source,
                        &m.note,
                    ])? {
                        skipped += 1;
                        continue;
                    }
                    let tags_json = if m.tags.is_empty() {
                        None
                    } else {
                        Some(serde_json::to_string(&m.tags)?)
                    };
                    insert_stmt.execute(params![
                        m.id,
                        ts_rfc,
                        m.category.to_string(),
                        m.metric_type,
                        m.value,
                        m.unit,
                        m.note,
                        tags_json,
                        m.source,
                    ])?;
                    imported += 1;
                    *by_type.entry(m.metric_type.clone()).or_insert(0) += 1;
                }

                // Daily snapshot upsert/replacement keyed by (source, type, local_date)
                let mut find_daily = conn.prepare(
                    "SELECT id, timestamp, value FROM metrics
                     WHERE source = ?1 AND type = ?2 AND timestamp >= ?3 AND timestamp < ?4
                     ORDER BY timestamp ASC",
                )?;
                let mut update_daily = conn.prepare(
                    "UPDATE metrics SET timestamp = ?1, value = ?2, unit = ?3, note = ?4 WHERE id = ?5",
                )?;
                let mut delete_extra = conn.prepare("DELETE FROM metrics WHERE id = ?1")?;

                for (local_date, m) in daily_snapshots {
                    let (start, end_excl) = padded_utc_bounds(Some(*local_date), Some(*local_date))?;
                    let existing: Vec<(String, f64)> = find_daily
                        .query_map(params![&m.source, &m.metric_type, &start, &end_excl], |r| {
                            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, f64>(2)?))
                        })?
                        .filter_map(|res| res.ok())
                        .filter(|(_, ts_str, _)| {
                            DateTime::parse_from_rfc3339(ts_str)
                                .map(|dt| tz.date_of(dt.with_timezone(&Utc)) == *local_date)
                                .unwrap_or(false)
                        })
                        .map(|(id, _, val)| (id, val))
                        .collect();

                    if existing.len() == 1 && (existing[0].1 - m.value).abs() < 1e-6 {
                        skipped += 1;
                        continue;
                    }

                    let ts_rfc = m.timestamp.to_rfc3339();
                    if let Some((first_id, _)) = existing.first() {
                        update_daily.execute(params![
                            ts_rfc,
                            m.value,
                            m.unit,
                            m.note,
                            first_id,
                        ])?;
                        for (dup_id, _) in existing.iter().skip(1) {
                            delete_extra.execute(params![dup_id])?;
                        }
                    } else {
                        let tags_json = if m.tags.is_empty() {
                            None
                        } else {
                            Some(serde_json::to_string(&m.tags)?)
                        };
                        insert_stmt.execute(params![
                            m.id,
                            ts_rfc,
                            m.category.to_string(),
                            m.metric_type,
                            m.value,
                            m.unit,
                            m.note,
                            tags_json,
                            m.source,
                        ])?;
                    }

                    imported += 1;
                    *by_type.entry(m.metric_type.clone()).or_insert(0) += 1;
                }
            }

            Ok((imported, skipped, by_type))
        })
    }
}
