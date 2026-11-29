mod common;

use assert_cmd::Command;
use chrono::{DateTime, NaiveDate, Utc};
use openvital::core::tz::AppTz;
use openvital::models::config::Config;
use serde_json::Value;
use tempfile::TempDir;

#[allow(deprecated)]
fn cmd_in(dir: &TempDir) -> Command {
    let mut cmd = Command::cargo_bin("openvital").unwrap();
    cmd.env("OPENVITAL_HOME", dir.path());
    cmd
}

fn write_config(dir: &TempDir, toml_content: &str) {
    std::fs::write(dir.path().join("config.toml"), toml_content).unwrap();
}

#[test]
fn shanghai_0030_boundary_classified_as_nov_29_across_commands() {
    let dir = TempDir::new().unwrap();
    write_config(&dir, "timezone = \"Asia/Shanghai\"\n");

    // 2026-11-29T00:30:00+08:00 == 2026-11-28T16:30:00Z
    let rfc_ts = "2026-11-29T00:30:00+08:00";

    // 1. Log metric at 00:30+08:00
    let out = cmd_in(&dir)
        .args(["log", "weight", "72.4", "--date", rfc_ts])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{:?}",
        String::from_utf8_lossy(&out.stderr)
    );

    // show --date 2026-11-29 MUST include it; 2026-11-28 MUST NOT
    let show_29: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["show", "--date", "2026-11-29"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(show_29["data"]["entries"].as_array().unwrap().len(), 1);
    assert_eq!(show_29["data"]["entries"][0]["value"], 72.4);

    let show_28: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["show", "--date", "2026-11-28"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert!(show_28["data"]["entries"].as_array().unwrap().is_empty());

    // 2. Meal at 00:30+08:00 -> belongs to 2026-11-29, NOT 2026-11-28
    let out = cmd_in(&dir)
        .args([
            "meal",
            "add",
            "--slot",
            "snack",
            "--name",
            "Midnight Yogurt",
            "--kcal",
            "150",
            "--protein",
            "12",
            "--date",
            rfc_ts,
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{:?}",
        String::from_utf8_lossy(&out.stderr)
    );

    let list_29: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["meal", "list", "--date", "2026-11-29"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(list_29["data"]["count"], 1);

    let list_28: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["meal", "list", "--date", "2026-11-28"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(list_28["data"]["count"], 0);

    let summary_29: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["meal", "summary", "--date", "2026-11-29"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(summary_29["data"]["totals"]["kcal"], 150.0);

    // 3. Medication taken at 00:30+08:00 -> counts for 2026-11-29, NOT 2026-11-28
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
                "--started",
                "2026-11-27"
            ])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        cmd_in(&dir)
            .args(["med", "take", "metformin", "--date", rfc_ts])
            .output()
            .unwrap()
            .status
            .success()
    );
    let due_29: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["med", "due", "--date", "2026-11-29"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(
        due_29["data"]["count"], 0,
        "metformin already taken on 2026-11-29"
    );

    let due_28: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["med", "due", "--date", "2026-11-28"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(
        due_28["data"]["count"], 1,
        "metformin was NOT taken on 2026-11-28"
    );

    // 4. Report --from/--to respects Asia/Shanghai
    let rep_29: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["report", "--from", "2026-11-29", "--to", "2026-11-29"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(rep_29["data"]["days_with_entries"], 1);
    assert_eq!(rep_29["data"]["meals"]["meal_count"], 1);

    let rep_28: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["report", "--from", "2026-11-28", "--to", "2026-11-28"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(rep_28["data"]["total_entries"], 0);
    assert!(rep_28["data"]["meals"].is_null());

    // 5. Trend daily buckets under 2026-11-29, NOT 2026-11-28
    let trend: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["trend", "weight", "--period", "daily"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(trend["data"]["data"][0]["label"], "2026-11-29");
}

#[test]
fn shanghai_core_status_context_and_anomaly_boundary() {
    let (_dir, db) = common::setup_db();
    let config = Config {
        timezone: Some("Asia/Shanghai".to_string()),
        ..Config::default()
    };
    let tz = config.resolve_tz().unwrap();
    let nov29 = NaiveDate::from_ymd_opt(2026, 11, 29).unwrap();

    // Baseline 14 days of heart_rate = 70 bpm
    for i in 1..=14 {
        let d = nov29 - chrono::Duration::days(i);
        let mut m = openvital::models::metric::Metric::new("heart_rate".to_string(), 70.0);
        m.timestamp = tz.local_date_to_utc_noon(d);
        db.insert_metric(&m).unwrap();
    }

    // Outlier logged at 2026-11-29T00:30:00+08:00 (2026-11-28T16:30:00Z)
    let mut outlier = openvital::models::metric::Metric::new("heart_rate".to_string(), 125.0);
    outlier.timestamp = DateTime::parse_from_rfc3339("2026-11-28T16:30:00Z")
        .unwrap()
        .with_timezone(&Utc);
    db.insert_metric(&outlier).unwrap();

    let status = openvital::core::status::compute_for_date(&db, &config, nov29, &tz).unwrap();
    assert!(status.today.logged.contains(&"heart_rate".to_string()));
    assert_eq!(status.timezone, "Asia/Shanghai");

    let ctx =
        openvital::core::context::compute_for_date(&db, &config, 7, None, nov29, &tz).unwrap();
    assert_eq!(ctx.timezone, "Asia/Shanghai");
    assert_eq!(ctx.anomalies.len(), 1);
    assert_eq!(ctx.anomalies[0].value, 125.0);
}

#[test]
fn unset_or_empty_timezone_falls_back_to_system_local_and_invalid_errors() {
    let dir = TempDir::new().unwrap();
    // Unset timezone -> works and reports non-empty local timezone
    let out = cmd_in(&dir).args(["today"]).output().unwrap();
    assert!(out.status.success());
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["status"], "ok");
    let tz_name = json["data"]["timezone"].as_str().unwrap();
    assert!(!tz_name.is_empty());

    // Invalid timezone via `config set timezone` -> errors
    let bad = cmd_in(&dir)
        .args(["config", "set", "timezone", "Invalid/Nowhere"])
        .output()
        .unwrap();
    assert!(!bad.status.success());

    // Valid timezone via `config set timezone` -> succeeds
    let good = cmd_in(&dir)
        .args(["config", "set", "timezone", "Asia/Shanghai"])
        .output()
        .unwrap();
    assert!(good.status.success());

    // Verify AppTz system_local matches host local date
    let local_tz = AppTz::resolve(None).unwrap();
    assert_eq!(local_tz.today(), chrono::Local::now().date_naive());
}
