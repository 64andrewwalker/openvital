use assert_cmd::Command;
use openvital::db::Database;
use rusqlite::Connection;
use serde_json::Value;
use std::thread;
use tempfile::TempDir;

#[allow(deprecated)]
fn cmd_in(dir: &TempDir) -> Command {
    let mut cmd = Command::cargo_bin("openvital").unwrap();
    cmd.env("OPENVITAL_HOME", dir.path());
    cmd
}

#[allow(deprecated)]
fn cmd_in_path(path: &std::path::Path) -> Command {
    let mut cmd = Command::cargo_bin("openvital").unwrap();
    cmd.env("OPENVITAL_HOME", path);
    cmd
}

// ===========================================================================
// H1: Atomic med take + stock decrement + log delete reconciliation
// ===========================================================================

#[test]
fn h1_concurrent_med_take_atomic_stock_decrement() {
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "timezone = \"Asia/Shanghai\"\n",
    )
    .unwrap();

    assert!(
        cmd_in(&dir)
            .args([
                "med",
                "add",
                "metformin",
                "--dose",
                "500mg",
                "--freq",
                "daily",
                "--stock",
                "20",
            ])
            .output()
            .unwrap()
            .status
            .success()
    );

    let home = dir.path().to_path_buf();
    let handles: Vec<_> = (0..20)
        .map(|_| {
            let p = home.clone();
            thread::spawn(move || {
                let out = cmd_in_path(&p)
                    .args(["med", "take", "metformin"])
                    .output()
                    .unwrap();
                assert!(
                    out.status.success(),
                    "concurrent med take failed: {}",
                    String::from_utf8_lossy(&out.stderr)
                );
            })
        })
        .collect();

    for h in handles {
        h.join().unwrap();
    }

    let st: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["med", "status", "metformin"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(
        st["data"]["stock"], 0,
        "20 concurrent takes from stock 20 must leave stock == 0"
    );

    let show: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["show", "metformin", "--last", "30"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(show["data"]["entries"].as_array().unwrap().len(), 20);
}

#[test]
fn h1_log_delete_med_dose_reconciles_stock() {
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "timezone = \"Asia/Shanghai\"\n",
    )
    .unwrap();

    assert!(
        cmd_in(&dir)
            .args([
                "med",
                "add",
                "vitamin_d",
                "--freq",
                "daily",
                "--stock",
                "10",
            ])
            .output()
            .unwrap()
            .status
            .success()
    );

    let take: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["med", "take", "vitamin_d"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(take["data"]["remaining_stock"], 9);
    let entry_id = take["data"]["entry"]["id"].as_str().unwrap().to_string();

    // Deleting the dose row restores stock 9 -> 10 atomically
    let del: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["log", "delete", &entry_id])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(del["status"], "ok");
    assert_eq!(del["data"]["deleted"], true);
    assert_eq!(del["data"]["stock_restored"]["medication"], "vitamin_d");
    assert_eq!(del["data"]["stock_restored"]["remaining_stock"], 10);

    let st: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["med", "status", "vitamin_d"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(st["data"]["stock"], 10);
}

#[test]
fn h1_med_take_rollback_if_med_row_missing() {
    let dir = TempDir::new().unwrap();
    let db = Database::open(&dir.path().join("data.db")).unwrap();
    let mut dose = openvital::models::metric::Metric::new("ghost_med".to_string(), 1.0);
    dose.category = openvital::models::metric::Category::Medication;
    dose.source = "med_take".to_string();

    // Missing medication ID must fail AND roll back the dose insert atomically.
    let err = db.record_med_take_atomic(&dose, "nonexistent-med-id");
    assert!(err.is_err());
    assert!(
        db.query_by_type("ghost_med", Some(10)).unwrap().is_empty(),
        "failed stock update must roll back the metric dose insert"
    );
}

// ===========================================================================
// H2: Single source of truth for med schedule, due, and adherence
// ===========================================================================

#[test]
fn h2_med_schedule_daily_morning_evening_adherence_and_due() {
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "timezone = \"Asia/Shanghai\"\n",
    )
    .unwrap();

    assert!(
        cmd_in(&dir)
            .args([
                "med",
                "add",
                "calcium",
                "--freq",
                "daily",
                "--schedule",
                "morning,evening",
            ])
            .output()
            .unwrap()
            .status
            .success()
    );

    // Take 1 morning dose
    assert!(
        cmd_in(&dir)
            .args(["med", "take", "calcium", "--tags", "morning"])
            .output()
            .unwrap()
            .status
            .success()
    );

    // med due: evening still due, required_today=2, remaining_doses=1
    let due: Value =
        serde_json::from_slice(&cmd_in(&dir).args(["med", "due"]).output().unwrap().stdout)
            .unwrap();
    assert_eq!(due["data"]["count"], 1);
    assert_eq!(due["data"]["due"][0]["required_today"], 2);
    assert_eq!(due["data"]["due"][0]["remaining_doses"], 1);
    assert_eq!(
        due["data"]["due"][0]["due_slots"],
        serde_json::json!(["evening"])
    );

    // med status: required_today=2, adherent_today=false, adherence_7d=0.5 (50%)
    let st: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["med", "status", "calcium"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(st["data"]["required_today"], 2);
    assert_eq!(st["data"]["adherent_today"], false);
    let adh7 = st["data"]["adherence_7d"].as_f64().unwrap();
    assert!(
        (adh7 - 0.5).abs() < 1e-6,
        "expected 50% adherence_7d, got {adh7}"
    );

    // context: adherence_today == 0.5 and evening still in due
    let ctx: Value =
        serde_json::from_slice(&cmd_in(&dir).args(["context"]).output().unwrap().stdout).unwrap();
    let ctx_adh = ctx["data"]["medications"]["adherence_today"]
        .as_f64()
        .unwrap();
    assert!(
        (ctx_adh - 0.5).abs() < 1e-6,
        "expected 50% context adherence_today, got {ctx_adh}"
    );
    assert_eq!(
        ctx["data"]["medications"]["due"][0]["due_slots"],
        serde_json::json!(["evening"])
    );
}

#[test]
fn h2_med_schedule_duplicate_morning_tags_do_not_clear_evening() {
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "timezone = \"Asia/Shanghai\"\n",
    )
    .unwrap();

    assert!(
        cmd_in(&dir)
            .args([
                "med",
                "add",
                "metformin",
                "--freq",
                "2x_daily",
                "--schedule",
                "morning,evening",
            ])
            .output()
            .unwrap()
            .status
            .success()
    );

    // Take TWO doses tagged `morning`
    for _ in 0..2 {
        assert!(
            cmd_in(&dir)
                .args(["med", "take", "metformin", "--tags", "morning"])
                .output()
                .unwrap()
                .status
                .success()
        );
    }

    // `evening` must STILL be due!
    let due: Value =
        serde_json::from_slice(&cmd_in(&dir).args(["med", "due"]).output().unwrap().stdout)
            .unwrap();
    assert_eq!(due["data"]["count"], 1);
    assert_eq!(
        due["data"]["due"][0]["due_slots"],
        serde_json::json!(["evening"])
    );
    assert_eq!(due["data"]["due"][0]["remaining_doses"], 1);

    // `med status` must agree: NOT adherent today, 50% adherence
    let st: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["med", "status", "metformin"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(st["data"]["adherent_today"], false);
    assert!((st["data"]["adherence_7d"].as_f64().unwrap() - 0.5).abs() < 1e-6);
}

// ===========================================================================
// H3: Apple Health refreshed daily export idempotent replacement
// ===========================================================================

#[test]
fn h3_apple_health_refreshed_daily_export_replaces_snapshot() {
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "timezone = \"Asia/Shanghai\"\n",
    )
    .unwrap();

    let xml1 = r#"<?xml version="1.0" encoding="UTF-8"?>
<HealthData locale="en_US">
  <Record type="HKQuantityTypeIdentifierStepCount" sourceName="iPhone" unit="count" startDate="2026-11-29 09:00:00 +0800" endDate="2026-11-29 09:10:00 +0800" value="200"/>
</HealthData>"#;
    let xml2 = r#"<?xml version="1.0" encoding="UTF-8"?>
<HealthData locale="en_US">
  <Record type="HKQuantityTypeIdentifierStepCount" sourceName="iPhone" unit="count" startDate="2026-11-29 09:00:00 +0800" endDate="2026-11-29 09:10:00 +0800" value="200"/>
  <Record type="HKQuantityTypeIdentifierStepCount" sourceName="iPhone" unit="count" startDate="2026-11-29 10:00:00 +0800" endDate="2026-11-29 10:05:00 +0800" value="50"/>
</HealthData>"#;

    let f1 = dir.path().join("export1.xml");
    let f2 = dir.path().join("export2.xml");
    std::fs::write(&f1, xml1).unwrap();
    std::fs::write(&f2, xml2).unwrap();

    assert!(
        cmd_in(&dir)
            .args([
                "import",
                "--source",
                "apple-health",
                "--file",
                f1.to_str().unwrap()
            ])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        cmd_in(&dir)
            .args([
                "import",
                "--source",
                "apple-health",
                "--file",
                f2.to_str().unwrap()
            ])
            .output()
            .unwrap()
            .status
            .success()
    );

    let show: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["show", "steps", "--date", "2026-11-29"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let entries = show["data"]["entries"].as_array().unwrap();
    assert_eq!(
        entries.len(),
        1,
        "expected 1 replaced daily steps row, got {entries:?}"
    );
    assert_eq!(entries[0]["value"], 250.0);
}

// ===========================================================================
// H4: Apple Health intra-file dedup & overlapping sleep interval union
// ===========================================================================

#[test]
fn h4_apple_health_intra_file_dedup_and_overlapping_sleep_union() {
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "timezone = \"Asia/Shanghai\"\n",
    )
    .unwrap();

    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<HealthData locale="en_US">
  <!-- Exact duplicate step record in the same file -->
  <Record type="HKQuantityTypeIdentifierStepCount" sourceName="iPhone" unit="count" startDate="2026-11-29 09:00:00 +0800" endDate="2026-11-29 09:10:00 +0800" value="300"/>
  <Record type="HKQuantityTypeIdentifierStepCount" sourceName="iPhone" unit="count" startDate="2026-11-29 09:00:00 +0800" endDate="2026-11-29 09:10:00 +0800" value="300"/>
  <!-- Overlapping Apple Watch & iPhone steps on same window: Watch takes priority -->
  <Record type="HKQuantityTypeIdentifierStepCount" sourceName="Apple Watch" unit="count" startDate="2026-11-29 10:00:00 +0800" endDate="2026-11-29 10:20:00 +0800" value="500"/>
  <Record type="HKQuantityTypeIdentifierStepCount" sourceName="iPhone" unit="count" startDate="2026-11-29 10:00:00 +0800" endDate="2026-11-29 10:20:00 +0800" value="450"/>
  <!-- Overlapping Asleep + AsleepCore covering the same 2 hours => 2.0h total, NOT 4.0h -->
  <Record type="HKCategoryTypeIdentifierSleepAnalysis" sourceName="iPhone" startDate="2026-11-29 01:00:00 +0800" endDate="2026-11-29 03:00:00 +0800" value="HKCategoryValueSleepAnalysisAsleep"/>
  <Record type="HKCategoryTypeIdentifierSleepAnalysis" sourceName="Apple Watch" startDate="2026-11-29 01:00:00 +0800" endDate="2026-11-29 03:00:00 +0800" value="HKCategoryValueSleepAnalysisAsleepCore"/>
</HealthData>"#;

    let xml_path = dir.path().join("dup_overlap.xml");
    std::fs::write(&xml_path, xml).unwrap();

    let res: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args([
                "import",
                "--source",
                "apple-health",
                "--file",
                xml_path.to_str().unwrap(),
            ])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(res["status"], "ok");

    let show: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["show", "--date", "2026-11-29"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let entries = show["data"]["entries"].as_array().unwrap();
    let steps = entries.iter().find(|e| e["type"] == "steps").unwrap();
    assert_eq!(steps["value"], 800.0, "expected 300 + 500 = 800 steps");

    let sleep = entries.iter().find(|e| e["type"] == "sleep_hours").unwrap();
    assert_eq!(sleep["value"], 2.0, "expected 2.0h unioned sleep, not 4.0h");
}

// ===========================================================================
// H5: Config concurrent edit safety & unknown TOML preservation
// ===========================================================================

#[test]
fn h5_config_preserves_unknown_toml_and_handles_concurrent_edits() {
    let dir = TempDir::new().unwrap();
    let cfg_path = dir.path().join("config.toml");
    std::fs::write(
        &cfg_path,
        r#"custom_top = "keep_me"

[custom_section]
api_key = "secret-123"
enabled = true

[profile]
extra_note = "preserve_profile_extra"
"#,
    )
    .unwrap();

    // Run concurrent config set + profile set
    let home = dir.path().to_path_buf();
    let h1 = {
        let p = home.clone();
        thread::spawn(move || {
            for i in 0..5 {
                let out = cmd_in_path(&p)
                    .args(["config", "set", &format!("alias.k{i}"), "weight"])
                    .output()
                    .unwrap();
                assert!(
                    out.status.success(),
                    "{:?}",
                    String::from_utf8_lossy(&out.stderr)
                );
            }
            let out = cmd_in_path(&p)
                .args(["config", "set", "timezone", "Asia/Shanghai"])
                .output()
                .unwrap();
            assert!(out.status.success());
        })
    };
    let h2 = {
        let p = home.clone();
        thread::spawn(move || {
            for _ in 0..5 {
                let out = cmd_in_path(&p)
                    .args([
                        "profile",
                        "set",
                        "--height-cm",
                        "176",
                        "--calorie-budget",
                        "1800",
                    ])
                    .output()
                    .unwrap();
                assert!(
                    out.status.success(),
                    "{:?}",
                    String::from_utf8_lossy(&out.stderr)
                );
            }
        })
    };
    h1.join().unwrap();
    h2.join().unwrap();

    let final_raw = std::fs::read_to_string(&cfg_path).unwrap();
    let table: toml::Table =
        toml::from_str(&final_raw).expect("config.toml must remain valid TOML");
    assert_eq!(table["custom_top"].as_str(), Some("keep_me"));
    assert_eq!(
        table["custom_section"]["api_key"].as_str(),
        Some("secret-123")
    );
    assert_eq!(table["custom_section"]["enabled"].as_bool(), Some(true));
    assert_eq!(
        table["profile"]["extra_note"].as_str(),
        Some("preserve_profile_extra")
    );
    assert_eq!(table["timezone"].as_str(), Some("Asia/Shanghai"));
    assert_eq!(table["profile"]["height_cm"].as_float(), Some(176.0));
    assert_eq!(table["profile"]["calorie_budget"].as_float(), Some(1800.0));
}

// ===========================================================================
// H6: Timezone-aware date-scoped export
// ===========================================================================

#[test]
fn h6_export_respects_configured_timezone() {
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "timezone = \"Asia/Shanghai\"\n",
    )
    .unwrap();

    // 2026-11-29T00:30:00+08:00 == 2026-11-28T16:30:00Z
    assert!(
        cmd_in(&dir)
            .args([
                "log",
                "weight",
                "72.5",
                "--date",
                "2026-11-29T00:30:00+08:00",
            ])
            .output()
            .unwrap()
            .status
            .success()
    );

    // JSON export on 2026-11-29 MUST include it with UTC timestamp
    let exp29: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args([
                "export",
                "--format",
                "json",
                "--from",
                "2026-11-29",
                "--to",
                "2026-11-29",
            ])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let arr29 = exp29.as_array().unwrap();
    assert_eq!(arr29.len(), 1);
    assert_eq!(arr29[0]["timestamp"], "2026-11-28T16:30:00Z");

    // JSON export on 2026-11-28 MUST exclude it
    let exp28: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args([
                "export",
                "--format",
                "json",
                "--from",
                "2026-11-28",
                "--to",
                "2026-11-28",
            ])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert!(exp28.as_array().unwrap().is_empty());

    // CSV export on 2026-11-29 MUST include it
    let csv29 = String::from_utf8(
        cmd_in(&dir)
            .args([
                "export",
                "--format",
                "csv",
                "--from",
                "2026-11-29",
                "--to",
                "2026-11-29",
            ])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(csv29.lines().count(), 2);
}

// ===========================================================================
// M1: Atomic schema migration & reject future schema version
// ===========================================================================

#[test]
fn m1_migration_rejects_future_schema_version() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("future.db");
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.pragma_update(None, "user_version", 99).unwrap();
    }

    let err = Database::open(&db_path)
        .err()
        .expect("future schema version must fail");
    let msg = err.to_string().to_lowercase();
    assert!(
        msg.contains("99") && (msg.contains("unsupported") || msg.contains("version")),
        "expected clear unsupported version error, got: {msg}"
    );
}

// ===========================================================================
// M2: Consistent medication date/course eligibility & restarted course isolation
// ===========================================================================

#[test]
fn m2_med_course_eligibility_historical_future_and_restart() {
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "timezone = \"Asia/Shanghai\"\n",
    )
    .unwrap();

    // 1. Med started Nov 20, stopped Nov 29 -> MUST still appear on Nov 28 `med due`
    assert!(
        cmd_in(&dir)
            .args([
                "med",
                "add",
                "old_med",
                "--freq",
                "daily",
                "--started",
                "2026-11-20",
            ])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        cmd_in(&dir)
            .args(["med", "stop", "old_med", "--date", "2026-11-29"])
            .output()
            .unwrap()
            .status
            .success()
    );

    let due_28: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["med", "due", "--date", "2026-11-28"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert!(
        due_28["data"]["due"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["name"] == "old_med"),
        "med stopped Nov 29 should still be due on Nov 28: {due_28}"
    );

    let due_29: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["med", "due", "--date", "2026-11-29"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert!(
        !due_29["data"]["due"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["name"] == "old_med"),
        "med stopped Nov 29 should NOT be due on Nov 29: {due_29}"
    );

    // 2. Future-start med -> NOT counted as missed today in `med status` or `status`
    assert!(
        cmd_in(&dir)
            .args([
                "med",
                "add",
                "future_med",
                "--freq",
                "daily",
                "--started",
                "2099-01-01",
            ])
            .output()
            .unwrap()
            .status
            .success()
    );
    let st_future: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["med", "status", "future_med"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert!(
        st_future["data"]["adherent_today"].is_null(),
        "future-start med must not be marked non-adherent today: {st_future}"
    );
    let daily_st: Value =
        serde_json::from_slice(&cmd_in(&dir).args(["status"]).output().unwrap().stdout).unwrap();
    let missed = daily_st["data"]["medications"]["missed"]
        .as_array()
        .unwrap();
    assert!(
        !missed
            .iter()
            .any(|m| m.as_str().unwrap_or("").contains("future_med")),
        "future-start med must not appear in missed: {missed:?}"
    );

    // 3. Restarted course must NOT be satisfied by dose from prior stopped course
    assert!(
        cmd_in(&dir)
            .args(["med", "add", "restarted_med", "--freq", "daily"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        cmd_in(&dir)
            .args(["med", "take", "restarted_med"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        cmd_in(&dir)
            .args(["med", "stop", "restarted_med"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        cmd_in(&dir)
            .args(["med", "add", "restarted_med", "--freq", "daily"])
            .output()
            .unwrap()
            .status
            .success()
    );

    let due_restarted: Value =
        serde_json::from_slice(&cmd_in(&dir).args(["med", "due"]).output().unwrap().stdout)
            .unwrap();
    assert!(
        due_restarted["data"]["due"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["name"] == "restarted_med"),
        "restarted course should still be due despite prior stopped course's dose: {due_restarted}"
    );
}

// ===========================================================================
// M3 & M4: Calorie reader (med filter + kJ normalization) & consistent trend/correlation
// ===========================================================================

#[test]
fn m3_calorie_reader_excludes_medication_and_normalizes_kj() {
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "timezone = \"Asia/Shanghai\"\n",
    )
    .unwrap();

    // Add a medication coincidentally named "calories_in" and take it
    assert!(
        cmd_in(&dir)
            .args(["med", "add", "calories_in", "--freq", "daily"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        cmd_in(&dir)
            .args(["med", "take", "calories_in", "--date", "2026-11-29"])
            .output()
            .unwrap()
            .status
            .success()
    );

    // Import a CSV row with unit = kJ (4184 kJ == 1000 kcal)
    let csv_path = dir.path().join("energy.csv");
    std::fs::write(
        &csv_path,
        "timestamp,type,value,unit,note,tags,source\n2026-11-29T04:00:00Z,calories_in,4184,kJ,,[],import\n",
    )
    .unwrap();
    assert!(
        cmd_in(&dir)
            .args([
                "import",
                "--source",
                "csv",
                "--file",
                csv_path.to_str().unwrap()
            ])
            .output()
            .unwrap()
            .status
            .success()
    );

    // meal summary must show 1000.0 kcal (NOT 4184, NOT 1001!)
    let sum: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["meal", "summary", "--date", "2026-11-29"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(sum["data"]["legacy_calories_in_kcal"], 1000.0);
    assert_eq!(sum["data"]["effective_kcal"], 1000.0);

    // Incompatible unit errors cleanly
    let bad_csv = dir.path().join("bad_energy.csv");
    std::fs::write(
        &bad_csv,
        "timestamp,type,value,unit,note,tags,source\n2026-11-30T04:00:00Z,calories_in,50,bananas,,[],import\n",
    )
    .unwrap();
    assert!(
        cmd_in(&dir)
            .args([
                "import",
                "--source",
                "csv",
                "--file",
                bad_csv.to_str().unwrap()
            ])
            .output()
            .unwrap()
            .status
            .success()
    );
    let bad_sum = cmd_in(&dir)
        .args(["meal", "summary", "--date", "2026-11-30"])
        .output()
        .unwrap();
    assert!(
        !bad_sum.status.success(),
        "incompatible energy unit must fail cleanly"
    );
}

#[test]
fn m4_calories_in_trend_consistent_daily_sum_and_meal_correlation() {
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "timezone = \"Asia/Shanghai\"\n",
    )
    .unwrap();

    // Two legacy calories_in logs on same day with NO meals yet -> must SUM to 1200 (not average 600)
    assert!(
        cmd_in(&dir)
            .args(["log", "calories_in", "500", "--date", "2026-11-25"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        cmd_in(&dir)
            .args(["log", "calories_in", "700", "--date", "2026-11-25"])
            .output()
            .unwrap()
            .status
            .success()
    );

    let trend_before: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["trend", "calories_in", "--period", "daily"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(trend_before["data"]["data"][0]["avg"], 1200.0);

    // Now add meal-only calorie dates + weight on 3 days and correlate calories_in,weight
    for (date, kcal, weight) in [
        ("2026-11-26", "1500", "70.0"),
        ("2026-11-27", "1800", "71.0"),
        ("2026-11-28", "2100", "72.0"),
    ] {
        assert!(
            cmd_in(&dir)
                .args([
                    "meal", "add", "--slot", "lunch", "--name", "Meal", "--kcal", kcal, "--date",
                    date
                ])
                .output()
                .unwrap()
                .status
                .success()
        );
        assert!(
            cmd_in(&dir)
                .args(["log", "weight", weight, "--date", date])
                .output()
                .unwrap()
                .status
                .success()
        );
    }

    let corr: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["trend", "--correlate", "calories_in,weight"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(corr["data"]["data_points"], 3);
    assert!((corr["data"]["coefficient"].as_f64().unwrap() - 1.0).abs() < 0.01);
}

// ===========================================================================
// M5: Meals-only report empty-state check
// ===========================================================================

#[test]
fn m5_meals_only_report_does_not_say_no_data() {
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "timezone = \"Asia/Shanghai\"\n",
    )
    .unwrap();

    assert!(
        cmd_in(&dir)
            .args([
                "meal",
                "add",
                "--slot",
                "dinner",
                "--name",
                "Grilled Fish",
                "--kcal",
                "620",
                "--date",
                "2026-11-29",
            ])
            .output()
            .unwrap()
            .status
            .success()
    );

    let human = cmd_in(&dir)
        .args([
            "--human",
            "report",
            "--from",
            "2026-11-29",
            "--to",
            "2026-11-29",
        ])
        .output()
        .unwrap();
    assert!(human.status.success());
    let stdout = String::from_utf8_lossy(&human.stdout);
    assert!(
        !stdout.contains("No data in this period"),
        "meals-only report must not say 'No data in this period': {stdout}"
    );
    assert!(stdout.contains("Meals: 1"));

    let json: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["report", "--from", "2026-11-29", "--to", "2026-11-29"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(json["data"]["total_entries"], 0);
    assert_eq!(json["data"]["has_data"], true);
    assert_eq!(json["data"]["meals"]["meal_count"], 1);
}

// ===========================================================================
// M6: Finite, non-negative validation everywhere
// ===========================================================================

#[test]
fn m6_finite_non_negative_validation_meals_config_profile() {
    let dir = TempDir::new().unwrap();

    // Huge 1e308 overflows round1 -> rejected in meal, profile, config
    assert!(
        !cmd_in(&dir)
            .args([
                "meal", "add", "--slot", "lunch", "--name", "Huge", "--kcal", "1e308"
            ])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        !cmd_in(&dir)
            .args(["config", "set", "calorie_budget", "NaN"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        !cmd_in(&dir)
            .args(["config", "set", "calorie_budget", "-100"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        !cmd_in(&dir)
            .args(["config", "set", "height", "inf"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        !cmd_in(&dir)
            .args(["profile", "set", "--calorie-budget", "1e308"])
            .output()
            .unwrap()
            .status
            .success()
    );

    // Preset with large value scaled to overflow -> rejected cleanly
    assert!(
        cmd_in(&dir)
            .args([
                "meal", "preset", "add", "--name", "big", "--slot", "snack", "--kcal", "1e300"
            ])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        !cmd_in(&dir)
            .args(["meal", "add", "--preset", "big", "--scale", "1e10"])
            .output()
            .unwrap()
            .status
            .success()
    );
}

// ===========================================================================
// M7: Truncated Apple Health XML rejection & finite validation
// ===========================================================================

#[test]
fn m7_apple_health_rejects_truncated_xml_and_non_finite_values() {
    let dir = TempDir::new().unwrap();

    // Truncated XML (no closing </HealthData>)
    let trunc = dir.path().join("truncated.xml");
    std::fs::write(
        &trunc,
        r#"<?xml version="1.0" encoding="UTF-8"?>
<HealthData locale="en_US">
  <Record type="HKQuantityTypeIdentifierBodyMass" sourceName="Scale" unit="kg" startDate="2026-11-29 08:00:00 +0800" endDate="2026-11-29 08:00:00 +0800" value="72.0"/>
"#,
    )
    .unwrap();

    let out = cmd_in(&dir)
        .args([
            "import",
            "--source",
            "apple-health",
            "--file",
            trunc.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!out.status.success(), "truncated XML must fail");

    // Zero rows committed
    let show: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["show", "weight"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert!(show["data"]["entries"].as_array().unwrap().is_empty());

    // NaN value rejected cleanly (not raw SQL NOT NULL error)
    let nan_xml = dir.path().join("nan.xml");
    std::fs::write(
        &nan_xml,
        r#"<?xml version="1.0" encoding="UTF-8"?>
<HealthData locale="en_US">
  <Record type="HKQuantityTypeIdentifierBodyMass" sourceName="Scale" unit="kg" startDate="2026-11-29 08:00:00 +0800" endDate="2026-11-29 08:00:00 +0800" value="NaN"/>
</HealthData>"#,
    )
    .unwrap();
    let nan_out = cmd_in(&dir)
        .args([
            "import",
            "--source",
            "apple-health",
            "--file",
            nan_xml.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!nan_out.status.success());
    let stderr = String::from_utf8_lossy(&nan_out.stderr);
    assert!(
        !stderr.contains("NOT NULL"),
        "should not leak raw SQL error: {stderr}"
    );
}

// ===========================================================================
// M8: Checked date arithmetic (zero Chrono panics)
// ===========================================================================

#[test]
fn m8_checked_date_arithmetic_no_panics() {
    let dir = TempDir::new().unwrap();

    let cases: &[&[&str]] = &[
        &["meal", "list", "--days", "4294967295"],
        &["note", "list", "--days", "4294967295"],
        &["context", "--days", "4294967295"],
        &["anomaly", "--days", "4294967295"],
        &["med", "status", "--last", "4294967295"],
        &["log", "purge", "--before", "+262142-12-31"],
    ];

    for args in cases {
        let out = cmd_in(&dir).args(*args).output().unwrap();
        assert_eq!(
            out.status.code(),
            Some(1),
            "expected structured exit 1 (not panic 101) for {:?}, got {:?}, stderr={}",
            args,
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        );
        let err_json: Value = serde_json::from_slice(&out.stderr).unwrap_or_else(|e| {
            panic!(
                "expected JSON error envelope on stderr for {:?}, got '{}': {}",
                args,
                String::from_utf8_lossy(&out.stderr),
                e
            )
        });
        assert_eq!(err_json["status"], "error");
    }
}

// ===========================================================================
// M9: Context notes byte budget
// ===========================================================================

#[test]
fn m9_context_notes_capped_while_note_list_untruncated() {
    let dir = TempDir::new().unwrap();
    let long_text = "A".repeat(2000);

    for i in 0..10 {
        assert!(
            cmd_in(&dir)
                .args(["note", "add", &format!("note-{i}-{}", long_text)])
                .output()
                .unwrap()
                .status
                .success()
        );
    }

    // `note list` keeps full untruncated text
    let list: Value =
        serde_json::from_slice(&cmd_in(&dir).args(["note", "list"]).output().unwrap().stdout)
            .unwrap();
    assert_eq!(list["data"]["count"], 10);
    assert!(list["data"]["notes"][0]["text"].as_str().unwrap().len() > 2000);

    // `context` caps each excerpt (<= 280 chars) and total notes budget (<= 3072 bytes) with truncated: true
    let ctx: Value =
        serde_json::from_slice(&cmd_in(&dir).args(["context"]).output().unwrap().stdout).unwrap();
    let ctx_notes = ctx["data"]["notes"].as_array().unwrap();
    assert!(!ctx_notes.is_empty());
    let mut total_bytes = 0usize;
    for n in ctx_notes {
        let t = n["text"].as_str().unwrap();
        assert!(
            t.chars().count() <= 280,
            "note excerpt exceeded 280 chars: {}",
            t.chars().count()
        );
        assert_eq!(n["truncated"], true);
        total_bytes += t.len();
    }
    assert!(
        total_bytes <= 3072,
        "total context notes bytes exceeded 3KB: {total_bytes}"
    );
}

// ===========================================================================
// M10: Honor `note list --date` & `show <type> --date`
// ===========================================================================

#[test]
fn m10_note_list_date_and_show_type_date_filtering() {
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "timezone = \"Asia/Shanghai\"\n",
    )
    .unwrap();

    assert!(
        cmd_in(&dir)
            .args(["note", "add", "Nov 28 note", "--date", "2026-11-28"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        cmd_in(&dir)
            .args(["note", "add", "Nov 29 note", "--date", "2026-11-29"])
            .output()
            .unwrap()
            .status
            .success()
    );

    let list_28: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["note", "list", "--date", "2026-11-28"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(list_28["data"]["count"], 1);
    assert_eq!(list_28["data"]["notes"][0]["text"], "Nov 28 note");

    // Log weight + take unrelated medication on same date
    assert!(
        cmd_in(&dir)
            .args(["log", "weight", "72.0", "--date", "2026-11-29"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        cmd_in(&dir)
            .args(["med", "add", "metformin", "--freq", "daily"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        cmd_in(&dir)
            .args(["med", "take", "metformin", "--date", "2026-11-29"])
            .output()
            .unwrap()
            .status
            .success()
    );

    // `show weight --date 2026-11-29` must return ONLY weight, NOT metformin
    let show_w: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["show", "weight", "--date", "2026-11-29"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let entries = show_w["data"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["type"], "weight");
}

// ===========================================================================
// M11: Wire `--config <path>`
// ===========================================================================

#[test]
fn m11_global_config_flag_reads_and_writes_alt_toml() {
    let dir = TempDir::new().unwrap();
    let alt_cfg = dir.path().join("alt.toml");
    let default_cfg = dir.path().join("config.toml");

    assert!(
        cmd_in(&dir)
            .args([
                "--config",
                alt_cfg.to_str().unwrap(),
                "config",
                "set",
                "timezone",
                "America/New_York",
            ])
            .output()
            .unwrap()
            .status
            .success()
    );

    assert!(alt_cfg.exists(), "alt.toml should have been created");
    assert!(
        !default_cfg.exists(),
        "default config.toml should NOT be touched"
    );

    let show_alt: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["--config", alt_cfg.to_str().unwrap(), "config", "show"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(show_alt["data"]["config"]["timezone"], "America/New_York");
}

// ===========================================================================
// M12: Unambiguous custom metric logging (`log add <metric> <value>`)
// ===========================================================================

#[test]
fn m12_log_add_subcommand_logs_reserved_metric_names() {
    let dir = TempDir::new().unwrap();

    for (name, val) in [("edit", "3.5"), ("delete", "1"), ("purge", "2")] {
        let out: Value = serde_json::from_slice(
            &cmd_in(&dir)
                .args(["log", "add", name, val, "--note", "custom metric"])
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();
        assert_eq!(
            out["status"], "ok",
            "failed to log reserved metric name '{name}': {out}"
        );
        assert_eq!(out["data"]["entry"]["type"], name);
    }

    let show: Value =
        serde_json::from_slice(&cmd_in(&dir).args(["show", "edit"]).output().unwrap().stdout)
            .unwrap();
    assert_eq!(show["data"]["entries"].as_array().unwrap().len(), 1);
    assert_eq!(show["data"]["entries"][0]["value"], 3.5);
}
