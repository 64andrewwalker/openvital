use openvital::core::meal::{self, AddMealParams};
use openvital::core::note::{self, AddNoteParams};
use openvital::db::Database;
use openvital::models::config::Config;
use rusqlite::Connection;
use tempfile::TempDir;

/// Create a synthetic v0.5.0 SQLite DB with exact v0.5.0 DDL and populated rows,
/// then open it with v0.6.0 `Database::open` and verify:
/// 1. Zero data loss across metrics, goals, and medications
/// 2. New medication columns exist (defaulting to NULL for legacy rows)
/// 3. New tables (meals, meal_presets, notes) are created and usable
/// 4. Re-opening is completely idempotent
#[test]
fn v050_database_migrates_cleanly_without_data_loss_and_is_idempotent() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("data.db");

    {
        let conn = Connection::open(&db_path).unwrap();
        // Exact v0.5.0 schema
        conn.execute_batch(
            "CREATE TABLE metrics (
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
            CREATE INDEX idx_metrics_type_ts ON metrics(type, timestamp);
            CREATE INDEX idx_metrics_ts ON metrics(timestamp);

            CREATE TABLE goals (
                id           TEXT PRIMARY KEY,
                metric_type  TEXT NOT NULL,
                target_value REAL NOT NULL,
                direction    TEXT NOT NULL,
                timeframe    TEXT NOT NULL,
                active       INTEGER NOT NULL DEFAULT 1,
                created_at   TEXT NOT NULL
            );
            CREATE INDEX idx_goals_type ON goals(metric_type, active);

            CREATE TABLE medications (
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
            CREATE UNIQUE INDEX idx_medications_name_active
                ON medications(name) WHERE active = 1;
            CREATE INDEX idx_medications_active ON medications(active);

            INSERT INTO metrics (id, timestamp, category, type, value, unit, note, tags, source)
            VALUES ('m1', '2026-02-18T08:00:00Z', 'body', 'weight', 78.5, 'kg', 'v0.5 entry', '[\"morning\"]', 'manual');

            INSERT INTO goals (id, metric_type, target_value, direction, timeframe, active, created_at)
            VALUES ('g1', 'weight', 72.0, 'below', 'monthly', 1, '2026-02-18T08:00:00Z');

            INSERT INTO medications (id, name, dose, dose_value, dose_unit, route, frequency, active, started_at, note, created_at)
            VALUES ('med1', 'vitamin_d', '2000IU', 2000.0, 'IU', 'oral', 'daily', 1, '2026-02-18T08:00:00Z', 'legacy med', '2026-02-18T08:00:00Z');",
        )
        .unwrap();
        let ver: i32 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(ver, 0);
    }

    // First open: runs migration v0 -> v2
    let db = Database::open(&db_path).unwrap();
    let metrics = db.query_by_type("weight", Some(10)).unwrap();
    assert_eq!(metrics.len(), 1);
    assert_eq!(metrics[0].id, "m1");
    assert_eq!(metrics[0].value, 78.5);

    let goals = db.list_goals(true).unwrap();
    assert_eq!(goals.len(), 1);
    assert_eq!(goals[0].id, "g1");

    let meds = db.list_medications(false).unwrap();
    assert_eq!(meds.len(), 1);
    assert_eq!(meds[0].name, "vitamin_d");
    assert!(meds[0].schedule.is_empty());
    assert!(meds[0].timing.is_none());
    assert!(meds[0].stock.is_none());
    assert!(meds[0].refill_at.is_none());

    // Use new v0.6.0 tables on the migrated DB
    let config = Config {
        timezone: Some("Asia/Shanghai".to_string()),
        ..Config::default()
    };
    meal::add_meal(
        &db,
        &config,
        AddMealParams {
            slot: Some("lunch"),
            name: Some("Migrated Lunch"),
            kcal: Some(550.0),
            protein_g: Some(40.0),
            carbs_g: None,
            fat_g: None,
            veggies_g: None,
            fiber_g: None,
            fruit_g: None,
            tags: None,
            note: None,
            date: Some("2026-11-29"),
            source: None,
            preset: None,
            scale: None,
        },
    )
    .unwrap();
    note::add_note(
        &db,
        &config,
        AddNoteParams {
            text: "Post-migration check",
            category: Some("general"),
            tags: None,
            date: None,
        },
    )
    .unwrap();
    drop(db);

    // Second open: idempotent!
    let db2 = Database::open(&db_path).unwrap();
    assert_eq!(db2.query_by_type("weight", Some(10)).unwrap().len(), 1);
    assert_eq!(db2.query_all_meals().unwrap().len(), 1);

    let conn = Connection::open(&db_path).unwrap();
    let ver: i32 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(ver, openvital::db::migrate::SCHEMA_VERSION);
}
