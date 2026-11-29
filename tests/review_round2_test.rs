use assert_cmd::Command;
use openvital::db::Database;
use openvital::models::metric::Metric;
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
// R2-H1: `med edit` must not overwrite concurrent `stock` changes
// ===========================================================================

#[test]
fn r2_h1_concurrent_med_take_and_med_edit_preserve_stock() {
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
    let take_handles: Vec<_> = (0..10)
        .map(|_| {
            let p = home.clone();
            thread::spawn(move || {
                let out = cmd_in_path(&p)
                    .args(["med", "take", "metformin"])
                    .output()
                    .unwrap();
                assert!(
                    out.status.success(),
                    "med take failed: {}",
                    String::from_utf8_lossy(&out.stderr)
                );
            })
        })
        .collect();

    let edit_handles: Vec<_> = (0..10)
        .map(|i| {
            let p = home.clone();
            thread::spawn(move || {
                let out = cmd_in_path(&p)
                    .args(["med", "edit", "metformin", "--note", &format!("note-{i}")])
                    .output()
                    .unwrap();
                assert!(
                    out.status.success(),
                    "med edit failed: {}",
                    String::from_utf8_lossy(&out.stderr)
                );
            })
        })
        .collect();

    for h in take_handles {
        h.join().unwrap();
    }
    for h in edit_handles {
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
        st["data"]["stock"], 10,
        "10 parallel takes alongside 10 med edits must leave stock == 10 (no lost decrements)"
    );
}

// ===========================================================================
// R2-H2: Exact stock debit & course ID tracking for `med take` + `log delete`
// ===========================================================================

#[test]
fn r2_h2_zero_stock_take_and_delete_does_not_fabricate_stock() {
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "timezone = \"Asia/Shanghai\"\n",
    )
    .unwrap();

    assert!(
        cmd_in(&dir)
            .args(["med", "add", "iron", "--freq", "daily", "--stock", "0",])
            .output()
            .unwrap()
            .status
            .success()
    );

    let take: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["med", "take", "iron"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(take["data"]["remaining_stock"], 0);
    let entry_id = take["data"]["entry"]["id"].as_str().unwrap().to_string();

    // Deleting a dose taken at stock 0 must NOT increment stock from 0 -> 1!
    let del: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["log", "delete", &entry_id])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(del["data"]["deleted"], true);
    assert!(
        del["data"]["stock_restored"].is_null(),
        "deleting a 0-debit dose must not report restored stock: {del}"
    );

    let st: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["med", "status", "iron"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(st["data"]["stock"], 0, "stock must remain 0, never 0 -> 1");
}

#[test]
fn r2_h2_backdated_take_and_delete_targets_exact_course() {
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "timezone = \"Asia/Shanghai\"\n",
    )
    .unwrap();

    // Course 1: started Nov 10, stock 10, stopped Nov 20
    assert!(
        cmd_in(&dir)
            .args([
                "med",
                "add",
                "aspirin",
                "--freq",
                "daily",
                "--started",
                "2026-11-10",
                "--stock",
                "10",
            ])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        cmd_in(&dir)
            .args(["med", "stop", "aspirin", "--date", "2026-11-20"])
            .output()
            .unwrap()
            .status
            .success()
    );

    // Course 2: started Nov 25, stock 20 (active)
    assert!(
        cmd_in(&dir)
            .args([
                "med",
                "add",
                "aspirin",
                "--freq",
                "daily",
                "--started",
                "2026-11-25",
                "--stock",
                "20",
            ])
            .output()
            .unwrap()
            .status
            .success()
    );

    // Gap date Nov 22 (between Course 1 stop and Course 2 start) must fail cleanly
    let gap = cmd_in(&dir)
        .args(["med", "take", "aspirin", "--date", "2026-11-22"])
        .output()
        .unwrap();
    assert!(
        !gap.status.success(),
        "take on gap date with no active course must fail cleanly"
    );

    // Backdated take on Nov 15 -> must debit Course 1 (10 -> 9), NOT Course 2 (stays 20)!
    let take_old: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["med", "take", "aspirin", "--date", "2026-11-15"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(take_old["status"], "ok");
    assert_eq!(take_old["data"]["remaining_stock"], 9);
    let old_id = take_old["data"]["entry"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Verify Course 2 stock is still 20!
    let list: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["med", "list", "--all"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let meds = list["data"]["medications"].as_array().unwrap();
    let c1 = meds.iter().find(|m| m["active"] == false).unwrap();
    let c2 = meds.iter().find(|m| m["active"] == true).unwrap();
    assert_eq!(c1["stock"], 9);
    assert_eq!(c2["stock"], 20);

    // Deleting the Nov 15 dose restores Course 1 (9 -> 10) and leaves Course 2 at 20!
    let del: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["log", "delete", &old_id])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(del["data"]["stock_restored"]["remaining_stock"], 10);

    let list_after: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["med", "list", "--all"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let meds_after = list_after["data"]["medications"].as_array().unwrap();
    let c1_after = meds_after.iter().find(|m| m["active"] == false).unwrap();
    let c2_after = meds_after.iter().find(|m| m["active"] == true).unwrap();
    assert_eq!(c1_after["stock"], 10);
    assert_eq!(c2_after["stock"], 20);
}

#[test]
fn r2_h2_deleting_legacy_dose_without_debit_record_is_conservative_noop() {
    let dir = TempDir::new().unwrap();
    let db = Database::open(&dir.path().join("data.db")).unwrap();

    // Add active med with stock 5
    assert!(
        cmd_in(&dir)
            .args(["med", "add", "zinc", "--freq", "daily", "--stock", "5"])
            .output()
            .unwrap()
            .status
            .success()
    );

    // Insert a legacy medication dose directly into metrics (no row in med_dose_debits)
    let mut legacy = Metric::new("zinc".to_string(), 1.0);
    legacy.category = openvital::models::metric::Category::Medication;
    legacy.source = "med_take".to_string();
    let legacy_id = legacy.id.clone();
    db.insert_metric(&legacy).unwrap();
    drop(db);

    let del: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["log", "delete", &legacy_id])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(del["data"]["deleted"], true);
    assert!(del["data"]["stock_restored"].is_null());

    // Stock must still be 5 (no fabrication!)
    let st: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["med", "status", "zinc"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(st["data"]["stock"], 5);
}

// ===========================================================================
// R2-H3: Never chmod 0700 existing arbitrary --config parent directories
// ===========================================================================

#[cfg(unix)]
#[test]
fn r2_h3_custom_config_parent_dir_permissions_preserved() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new().unwrap();
    let custom_dir = dir.path().join("shared_cfg_dir");
    std::fs::create_dir(&custom_dir).unwrap();
    std::fs::set_permissions(&custom_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        std::fs::metadata(&custom_dir).unwrap().permissions().mode() & 0o777,
        0o755
    );

    let custom_cfg = custom_dir.join("settings.toml");
    let out = cmd_in(&dir)
        .args([
            "--config",
            custom_cfg.to_str().unwrap(),
            "profile",
            "set",
            "--height-cm",
            "170",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    // Custom directory must STILL be 0755!
    let dir_mode = std::fs::metadata(&custom_dir).unwrap().permissions().mode() & 0o777;
    assert_eq!(
        dir_mode, 0o755,
        "custom --config parent directory permissions must not be changed from 0755"
    );

    // Config file itself must still be 0600!
    let file_mode = std::fs::metadata(&custom_cfg).unwrap().permissions().mode() & 0o777;
    assert_eq!(file_mode, 0o600);
}

// ===========================================================================
// R2-H4: Apple Health partial step overlap prorating (not dropping whole phone interval)
// ===========================================================================

#[test]
fn r2_h4_apple_health_partial_step_overlap_prorates_non_overlapping_portion() {
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "timezone = \"Asia/Shanghai\"\n",
    )
    .unwrap();

    // iPhone 01:00-02:00 (60m) = 600 steps; Watch 01:30-01:31 (1m) = 10 steps
    // Expected: 59/60 * 600 + 10 = 590 + 10 = 600 steps (NOT 10!)
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<HealthData locale="en_US">
  <Record type="HKQuantityTypeIdentifierStepCount" sourceName="iPhone" unit="count" startDate="2026-11-29 01:00:00 +0800" endDate="2026-11-29 02:00:00 +0800" value="600"/>
  <Record type="HKQuantityTypeIdentifierStepCount" sourceName="Apple Watch" unit="count" startDate="2026-11-29 01:30:00 +0800" endDate="2026-11-29 01:31:00 +0800" value="10"/>
</HealthData>"#;
    let xml_path = dir.path().join("partial_overlap.xml");
    std::fs::write(&xml_path, xml).unwrap();

    let out = cmd_in(&dir)
        .args([
            "import",
            "--source",
            "apple-health",
            "--file",
            xml_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(out.status.success());

    let show: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["show", "steps", "--date", "2026-11-29"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let steps = show["data"]["entries"][0]["value"].as_f64().unwrap();
    assert!(
        (steps - 600.0).abs() <= 1.0,
        "expected ~600 steps (590 prorated iPhone + 10 Watch), got {steps}"
    );
}

// ===========================================================================
// R2-H5: Apple Health legacy direct-sample dedup when DB row has note IS NULL
// ===========================================================================

#[test]
fn r2_h5_apple_health_dedups_legacy_null_note_direct_sample() {
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "timezone = \"Asia/Shanghai\"\n",
    )
    .unwrap();

    // Seed a legacy `apple_health` heart_rate row with note = NULL
    let db = Database::open(&dir.path().join("data.db")).unwrap();
    let mut legacy_hr = Metric::new("heart_rate".to_string(), 64.0);
    legacy_hr.timestamp = chrono::DateTime::parse_from_rfc3339("2026-11-29T00:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    legacy_hr.source = "apple_health".to_string();
    legacy_hr.note = None;
    db.insert_metric(&legacy_hr).unwrap();
    drop(db);

    // Re-import matching Apple Watch sample (08:00+0800 == 00:00Z)
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<HealthData locale="en_US">
  <Record type="HKQuantityTypeIdentifierHeartRate" sourceName="Apple Watch" unit="count/min" startDate="2026-11-29 08:00:00 +0800" endDate="2026-11-29 08:00:00 +0800" value="64"/>
</HealthData>"#;
    let xml_path = dir.path().join("hr.xml");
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
    assert_eq!(res["data"]["imported"], 0);
    assert_eq!(res["data"]["skipped_duplicates"], 1);

    let show: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["show", "heart_rate"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(show["data"]["entries"].as_array().unwrap().len(), 1);
}

// ===========================================================================
// R2-M1: Present zero step snapshot replaces prior positive total
// ===========================================================================

#[test]
fn r2_m1_apple_health_zero_step_snapshot_replaces_positive_total() {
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
  <Record type="HKQuantityTypeIdentifierStepCount" sourceName="iPhone" unit="count" startDate="2026-11-29 09:00:00 +0800" endDate="2026-11-29 09:10:00 +0800" value="0"/>
</HealthData>"#;

    let f1 = dir.path().join("s1.xml");
    let f2 = dir.path().join("s2.xml");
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
    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0]["value"], 0.0,
        "explicit 0-step snapshot must replace prior 200 steps"
    );
}

// ===========================================================================
// R2-M2: Include note tags & JSON overhead in `context` notes byte budget
// ===========================================================================

#[test]
fn r2_m2_context_notes_budget_includes_tags_and_json_overhead() {
    let dir = TempDir::new().unwrap();
    let giant_tag = "T".repeat(50_000);

    assert!(
        cmd_in(&dir)
            .args(["note", "add", "short body", "--tags", &giant_tag])
            .output()
            .unwrap()
            .status
            .success()
    );

    let ctx: Value =
        serde_json::from_slice(&cmd_in(&dir).args(["context"]).output().unwrap().stdout).unwrap();
    let notes_json = serde_json::to_string(&ctx["data"]["notes"]).unwrap();
    assert!(
        notes_json.len() <= 3072,
        "serialized context.notes must stay within 3 KB budget, got {} bytes",
        notes_json.len()
    );
    assert_eq!(ctx["data"]["notes"][0]["truncated"], true);
}

// ===========================================================================
// R2-M3: Honor global `--date` in `log --batch`
// ===========================================================================

#[test]
fn r2_m3_log_batch_honors_global_date_flag() {
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "timezone = \"Asia/Shanghai\"\n",
    )
    .unwrap();

    let out = cmd_in(&dir)
        .args(["log", "--batch", "steps:44", "--date", "2026-11-28"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let show_28: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["show", "steps", "--date", "2026-11-28"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let entries = show_28["data"]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["value"], 44.0);
}
