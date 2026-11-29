use anyhow::{Result, bail};
use rusqlite::Connection;
use std::collections::HashSet;

pub const SCHEMA_VERSION: i32 = 2;

pub fn run(conn: &Connection) -> Result<()> {
    struct RollbackGuard<'a> {
        conn: &'a Connection,
        committed: bool,
    }
    impl Drop for RollbackGuard<'_> {
        fn drop(&mut self) {
            if !self.committed {
                let _ = self.conn.execute_batch("ROLLBACK");
            }
        }
    }

    conn.execute_batch("BEGIN IMMEDIATE")?;
    let mut guard = RollbackGuard {
        conn,
        committed: false,
    };

    let current_ver: i32 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if current_ver > SCHEMA_VERSION {
        bail!(
            "unsupported database schema version {} (this build supports up to version {})",
            current_ver,
            SCHEMA_VERSION
        );
    }

    // v1 baseline (v0.5.0 schema) — always idempotent
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS metrics (
            id         TEXT PRIMARY KEY,
            timestamp  TEXT NOT NULL,
            category   TEXT NOT NULL,
            type       TEXT NOT NULL,
            value      REAL NOT NULL,
            unit       TEXT NOT NULL,
            note       TEXT,
            tags       TEXT,
            source     TEXT NOT NULL DEFAULT 'manual'
        );
        CREATE INDEX IF NOT EXISTS idx_metrics_type_ts ON metrics(type, timestamp);
        CREATE INDEX IF NOT EXISTS idx_metrics_ts ON metrics(timestamp);

        CREATE TABLE IF NOT EXISTS goals (
            id           TEXT PRIMARY KEY,
            metric_type  TEXT NOT NULL,
            target_value REAL NOT NULL,
            direction    TEXT NOT NULL,
            timeframe    TEXT NOT NULL,
            active       INTEGER NOT NULL DEFAULT 1,
            created_at   TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_goals_type ON goals(metric_type, active);

        CREATE TABLE IF NOT EXISTS medications (
            id          TEXT PRIMARY KEY,
            name        TEXT NOT NULL,
            dose        TEXT,
            dose_value  REAL,
            dose_unit   TEXT,
            route       TEXT NOT NULL DEFAULT 'oral',
            frequency   TEXT NOT NULL,
            active      INTEGER NOT NULL DEFAULT 1,
            started_at  TEXT NOT NULL,
            stopped_at  TEXT,
            stop_reason TEXT,
            note        TEXT,
            created_at  TEXT NOT NULL
        );
        CREATE UNIQUE INDEX IF NOT EXISTS idx_medications_name_active
            ON medications(name) WHERE active = 1;
        CREATE INDEX IF NOT EXISTS idx_medications_active ON medications(active);",
    )?;

    // v2 upgrade (v0.6.0): non-destructive, idempotent column additions + new tables
    let existing_cols = table_columns(conn, "medications")?;
    for (col_name, col_def) in [
        ("schedule", "TEXT"),
        ("timing", "TEXT"),
        ("stock", "INTEGER"),
        ("refill_at", "INTEGER"),
    ] {
        if !existing_cols.contains(col_name) {
            conn.execute_batch(&format!(
                "ALTER TABLE medications ADD COLUMN {col_name} {col_def};"
            ))?;
        }
    }

    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS meals (
            id          TEXT PRIMARY KEY,
            timestamp   TEXT NOT NULL,
            slot        TEXT NOT NULL,
            name        TEXT NOT NULL,
            kcal        REAL,
            protein_g   REAL,
            carbs_g     REAL,
            fat_g       REAL,
            veggies_g   REAL,
            fiber_g     REAL,
            fruit_g     REAL,
            tags        TEXT,
            note        TEXT,
            source      TEXT NOT NULL DEFAULT 'manual',
            preset_name TEXT
        );
        CREATE INDEX IF NOT EXISTS idx_meals_ts ON meals(timestamp);
        CREATE INDEX IF NOT EXISTS idx_meals_slot_ts ON meals(slot, timestamp);

        CREATE TABLE IF NOT EXISTS meal_presets (
            id         TEXT PRIMARY KEY,
            name       TEXT NOT NULL UNIQUE,
            slot       TEXT,
            kcal       REAL,
            protein_g  REAL,
            carbs_g    REAL,
            fat_g      REAL,
            veggies_g  REAL,
            fiber_g    REAL,
            fruit_g    REAL,
            tags       TEXT,
            note       TEXT,
            created_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS notes (
            id        TEXT PRIMARY KEY,
            timestamp TEXT NOT NULL,
            category  TEXT NOT NULL DEFAULT 'general',
            text      TEXT NOT NULL,
            tags      TEXT
        );
        CREATE INDEX IF NOT EXISTS idx_notes_ts ON notes(timestamp);
        CREATE INDEX IF NOT EXISTS idx_notes_cat_ts ON notes(category, timestamp);

        CREATE TABLE IF NOT EXISTS med_dose_debits (
            metric_id     TEXT PRIMARY KEY,
            medication_id TEXT NOT NULL,
            stock_debited INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS idx_med_dose_debits_med ON med_dose_debits(medication_id);",
    )?;

    if current_ver < SCHEMA_VERSION {
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    }

    conn.execute_batch("COMMIT")?;
    guard.committed = true;

    Ok(())
}

fn table_columns(conn: &Connection, table: &str) -> Result<HashSet<String>> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(1))?;
    let mut cols = HashSet::new();
    for r in rows {
        cols.insert(r?);
    }
    Ok(cols)
}
