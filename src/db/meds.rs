use anyhow::{Result, bail};
use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, ToSql, params};
use std::str::FromStr;

use crate::models::med::{Frequency, MedTiming, Medication, Route};
use crate::models::metric::Metric;

use super::Database;

/// Partial column-level update for an active medication.
/// Only `Some(...)` fields are written in SQL so concurrent updates to other columns
/// (such as `stock` decrements from `med take`) are never overwritten by stale reads.
#[derive(Default)]
pub struct MedicationPatch {
    pub dose: Option<Option<String>>,
    pub dose_value: Option<Option<f64>>,
    pub dose_unit: Option<Option<String>>,
    pub route: Option<Route>,
    pub frequency: Option<Frequency>,
    pub schedule: Option<Vec<String>>,
    pub timing: Option<Option<MedTiming>>,
    pub stock: Option<i64>,
    pub refill_at: Option<i64>,
    pub note: Option<Option<String>>,
}

struct MedicationRow {
    id: String,
    name: String,
    dose: Option<String>,
    dose_value: Option<f64>,
    dose_unit: Option<String>,
    route: String,
    frequency: String,
    schedule: Option<String>,
    timing: Option<String>,
    stock: Option<i64>,
    refill_at: Option<i64>,
    active: bool,
    started_at: String,
    stopped_at: Option<String>,
    stop_reason: Option<String>,
    note: Option<String>,
    created_at: String,
}

fn row_to_medication(r: MedicationRow) -> Result<Medication> {
    let route = Route::from_str(&r.route).unwrap_or(Route::Oral);
    let frequency: Frequency = r.frequency.parse()?;
    let schedule: Vec<String> = match r.schedule {
        Some(ref s) if !s.trim().is_empty() => serde_json::from_str(s).unwrap_or_default(),
        _ => Vec::new(),
    };
    let timing: Option<MedTiming> = match r.timing {
        Some(ref t) if !t.trim().is_empty() => Some(t.parse()?),
        _ => None,
    };
    let started_at: DateTime<Utc> =
        DateTime::parse_from_rfc3339(&r.started_at)?.with_timezone(&Utc);
    let stopped_at: Option<DateTime<Utc>> = match r.stopped_at {
        Some(ref s) => Some(DateTime::parse_from_rfc3339(s)?.with_timezone(&Utc)),
        None => None,
    };
    let created_at: DateTime<Utc> =
        DateTime::parse_from_rfc3339(&r.created_at)?.with_timezone(&Utc);

    Ok(Medication {
        id: r.id,
        name: r.name,
        dose: r.dose,
        dose_value: r.dose_value,
        dose_unit: r.dose_unit,
        route,
        frequency,
        schedule,
        timing,
        stock: r.stock,
        refill_at: r.refill_at,
        active: r.active,
        started_at,
        stopped_at,
        stop_reason: r.stop_reason,
        note: r.note,
        created_at,
    })
}

const SELECT_COLS: &str = "id, name, dose, dose_value, dose_unit, route, frequency, schedule, timing, stock, refill_at, active, started_at, stopped_at, stop_reason, note, created_at";

macro_rules! map_row {
    ($row:expr) => {
        Ok(MedicationRow {
            id: $row.get(0)?,
            name: $row.get(1)?,
            dose: $row.get(2)?,
            dose_value: $row.get(3)?,
            dose_unit: $row.get(4)?,
            route: $row.get(5)?,
            frequency: $row.get(6)?,
            schedule: $row.get(7)?,
            timing: $row.get(8)?,
            stock: $row.get(9)?,
            refill_at: $row.get(10)?,
            active: $row.get(11)?,
            started_at: $row.get(12)?,
            stopped_at: $row.get(13)?,
            stop_reason: $row.get(14)?,
            note: $row.get(15)?,
            created_at: $row.get(16)?,
        })
    };
}

impl Database {
    pub fn insert_medication(&self, med: &Medication) -> Result<()> {
        let schedule_json = if med.schedule.is_empty() {
            None
        } else {
            Some(serde_json::to_string(&med.schedule)?)
        };
        let timing_str = med.timing.map(|t| t.to_string());
        self.conn.execute(
            "INSERT INTO medications (id, name, dose, dose_value, dose_unit, route, frequency, schedule, timing, stock, refill_at, active, started_at, stopped_at, stop_reason, note, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
            params![
                med.id,
                med.name,
                med.dose,
                med.dose_value,
                med.dose_unit,
                med.route.to_string(),
                med.frequency.to_string(),
                schedule_json,
                timing_str,
                med.stock,
                med.refill_at,
                med.active as i32,
                med.started_at.to_rfc3339(),
                med.stopped_at.map(|t| t.to_rfc3339()),
                med.stop_reason,
                med.note,
                med.created_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    pub fn update_medication(&self, med: &Medication) -> Result<bool> {
        let schedule_json = if med.schedule.is_empty() {
            None
        } else {
            Some(serde_json::to_string(&med.schedule)?)
        };
        let timing_str = med.timing.map(|t| t.to_string());
        let count = self.conn.execute(
            "UPDATE medications
             SET dose = ?1, dose_value = ?2, dose_unit = ?3, route = ?4, frequency = ?5,
                 schedule = ?6, timing = ?7, stock = ?8, refill_at = ?9, note = ?10
             WHERE id = ?11",
            params![
                med.dose,
                med.dose_value,
                med.dose_unit,
                med.route.to_string(),
                med.frequency.to_string(),
                schedule_json,
                timing_str,
                med.stock,
                med.refill_at,
                med.note,
                med.id,
            ],
        )?;
        Ok(count > 0)
    }

    /// Atomically patch only the explicitly specified columns of an active medication inside a
    /// `BEGIN IMMEDIATE` transaction, never overwriting concurrent `stock` changes when `patch.stock` is `None`.
    pub fn patch_active_medication_atomic(
        &self,
        name: &str,
        patch: &MedicationPatch,
    ) -> Result<Option<Medication>> {
        self.with_immediate_tx(|conn| {
            let select_sql =
                format!("SELECT {SELECT_COLS} FROM medications WHERE name = ?1 AND active = 1");
            let existing = {
                let mut stmt = conn.prepare(&select_sql)?;
                let mut rows = stmt.query_map(params![name], |row| map_row!(row))?;
                match rows.next() {
                    Some(r) => Some(row_to_medication(r?)?),
                    None => None,
                }
            };
            let Some(med) = existing else {
                return Ok(None);
            };

            let mut sets: Vec<String> = Vec::new();
            let mut values: Vec<Box<dyn ToSql>> = Vec::new();
            let mut push_col = |col: &str, val: Box<dyn ToSql>| {
                values.push(val);
                sets.push(format!("{col} = ?{}", values.len()));
            };

            if let Some(ref d) = patch.dose {
                push_col("dose", Box::new(d.clone()));
            }
            if let Some(dv) = patch.dose_value {
                push_col("dose_value", Box::new(dv));
            }
            if let Some(ref du) = patch.dose_unit {
                push_col("dose_unit", Box::new(du.clone()));
            }
            if let Some(ref r) = patch.route {
                push_col("route", Box::new(r.to_string()));
            }
            if let Some(ref f) = patch.frequency {
                push_col("frequency", Box::new(f.to_string()));
            }
            if let Some(ref sched) = patch.schedule {
                let sched_json = if sched.is_empty() {
                    None
                } else {
                    Some(serde_json::to_string(sched)?)
                };
                push_col("schedule", Box::new(sched_json));
            }
            if let Some(t) = patch.timing {
                push_col("timing", Box::new(t.map(|v| v.to_string())));
            }
            if let Some(st) = patch.stock {
                push_col("stock", Box::new(st));
            }
            if let Some(ra) = patch.refill_at {
                push_col("refill_at", Box::new(ra));
            }
            if let Some(ref n) = patch.note {
                push_col("note", Box::new(n.clone()));
            }

            if !sets.is_empty() {
                values.push(Box::new(med.id.clone()));
                let id_idx = values.len();
                let update_sql = format!(
                    "UPDATE medications SET {} WHERE id = ?{}",
                    sets.join(", "),
                    id_idx
                );
                let param_refs: Vec<&dyn ToSql> = values.iter().map(|v| v.as_ref()).collect();
                conn.execute(&update_sql, param_refs.as_slice())?;
            }

            let fetch_sql = format!("SELECT {SELECT_COLS} FROM medications WHERE id = ?1");
            let mut stmt = conn.prepare(&fetch_sql)?;
            let mut rows = stmt.query_map(params![&med.id], |row| map_row!(row))?;
            match rows.next() {
                Some(r) => Ok(Some(row_to_medication(r?)?)),
                None => Ok(None),
            }
        })
    }

    pub fn update_medication_stock(&self, id: &str, new_stock: i64) -> Result<bool> {
        let count = self.conn.execute(
            "UPDATE medications SET stock = ?1 WHERE id = ?2",
            params![new_stock, id],
        )?;
        Ok(count > 0)
    }

    /// Atomically insert a medication dose metric, decrement medication stock (clamped at 0),
    /// and record the exact `(metric_id, medication_id, stock_debited)` in `med_dose_debits`
    /// inside a single `BEGIN IMMEDIATE` transaction, returning the committed stock.
    pub fn record_med_take_atomic(&self, metric: &Metric, med_id: &str) -> Result<Option<i64>> {
        let tags_json = if metric.tags.is_empty() {
            None
        } else {
            Some(serde_json::to_string(&metric.tags)?)
        };
        let ts_rfc = metric.timestamp.to_rfc3339();
        let cat_str = metric.category.to_string();

        self.with_immediate_tx(|conn| {
            let current_stock: Option<Option<i64>> = conn
                .query_row(
                    "SELECT stock FROM medications WHERE id = ?1",
                    params![med_id],
                    |row| row.get::<_, Option<i64>>(0),
                )
                .optional()?;

            let Some(stock_opt) = current_stock else {
                bail!(
                    "medication '{}' no longer exists; dose insert rolled back",
                    med_id
                );
            };

            let (stock_debited, committed_stock) = match stock_opt {
                Some(s) if s > 0 => {
                    let new_stock: i64 = conn.query_row(
                        "UPDATE medications SET stock = stock - 1 WHERE id = ?1 RETURNING stock",
                        params![med_id],
                        |row| row.get(0),
                    )?;
                    (1i64, Some(new_stock))
                }
                other => (0i64, other),
            };

            conn.execute(
                "INSERT INTO metrics (id, timestamp, category, type, value, unit, note, tags, source)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    metric.id,
                    ts_rfc,
                    cat_str,
                    metric.metric_type,
                    metric.value,
                    metric.unit,
                    metric.note,
                    tags_json,
                    metric.source,
                ],
            )?;

            conn.execute(
                "INSERT INTO med_dose_debits (metric_id, medication_id, stock_debited)
                 VALUES (?1, ?2, ?3)",
                params![metric.id, med_id, stock_debited],
            )?;

            Ok(committed_stock)
        })
    }

    pub fn get_medication_by_name(&self, name: &str) -> Result<Option<Medication>> {
        let sql = format!("SELECT {SELECT_COLS} FROM medications WHERE name = ?1 AND active = 1");
        let mut stmt = self.conn.prepare(&sql)?;
        let mut rows = stmt.query_map(params![name], |row| map_row!(row))?;
        match rows.next() {
            Some(row) => Ok(Some(row_to_medication(row?)?)),
            None => Ok(None),
        }
    }

    pub fn get_medication_by_name_any(&self, name: &str) -> Result<Option<Medication>> {
        let sql = format!(
            "SELECT {SELECT_COLS} FROM medications WHERE name = ?1 ORDER BY active DESC, created_at DESC LIMIT 1"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let mut rows = stmt.query_map(params![name], |row| map_row!(row))?;
        match rows.next() {
            Some(row) => Ok(Some(row_to_medication(row?)?)),
            None => Ok(None),
        }
    }

    pub fn list_medications_by_name(&self, name: &str) -> Result<Vec<Medication>> {
        let sql = format!(
            "SELECT {SELECT_COLS} FROM medications WHERE name = ?1 ORDER BY started_at ASC, created_at ASC"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params![name], |row| map_row!(row))?;
        let mut meds = Vec::new();
        for row in rows {
            meds.push(row_to_medication(row?)?);
        }
        Ok(meds)
    }

    pub fn list_medications(&self, include_stopped: bool) -> Result<Vec<Medication>> {
        let sql = if include_stopped {
            format!("SELECT {SELECT_COLS} FROM medications ORDER BY name ASC")
        } else {
            format!("SELECT {SELECT_COLS} FROM medications WHERE active = 1 ORDER BY name ASC")
        };
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([], |row| map_row!(row))?;

        let mut meds = Vec::new();
        for row in rows {
            meds.push(row_to_medication(row?)?);
        }
        Ok(meds)
    }

    pub fn stop_medication(
        &self,
        name: &str,
        stopped_at: DateTime<Utc>,
        reason: Option<&str>,
    ) -> Result<bool> {
        let count = self.conn.execute(
            "UPDATE medications SET active = 0, stopped_at = ?1, stop_reason = ?2
             WHERE name = ?3 AND active = 1",
            params![stopped_at.to_rfc3339(), reason, name],
        )?;
        Ok(count > 0)
    }

    pub fn remove_medication(&self, name: &str) -> Result<bool> {
        let count = self
            .conn
            .execute("DELETE FROM medications WHERE name = ?1", params![name])?;
        Ok(count > 0)
    }
}
