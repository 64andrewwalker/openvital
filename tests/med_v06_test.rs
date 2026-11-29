use assert_cmd::Command;
use serde_json::Value;
use tempfile::TempDir;

#[allow(deprecated)]
fn cmd_in(dir: &TempDir) -> Command {
    let mut cmd = Command::cargo_bin("openvital").unwrap();
    cmd.env("OPENVITAL_HOME", dir.path());
    cmd
}

#[test]
fn med_schedule_timing_due_stock_and_refill_alerts() {
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "timezone = \"Asia/Shanghai\"\n",
    )
    .unwrap();

    // Invalid timing rejected
    let bad = cmd_in(&dir)
        .args([
            "med",
            "add",
            "badmed",
            "--freq",
            "daily",
            "--timing",
            "while_jogging",
        ])
        .output()
        .unwrap();
    assert!(!bad.status.success());

    // Add medication with schedule, timing, stock=3, refill-at=2
    let add: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args([
                "med",
                "add",
                "metformin",
                "--dose",
                "500mg",
                "--freq",
                "2x_daily",
                "--schedule",
                "morning,evening",
                "--timing",
                "with_food",
                "--stock",
                "3",
                "--refill-at",
                "2",
            ])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(add["status"], "ok");
    assert_eq!(
        add["data"]["schedule"],
        serde_json::json!(["morning", "evening"])
    );
    assert_eq!(add["data"]["timing"], "with_food");
    assert_eq!(add["data"]["stock"], 3);
    assert_eq!(add["data"]["refill_at"], 2);

    // Edit medication: change timing to before_meal, preserve schedule & stock
    let edit: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["med", "edit", "metformin", "--timing", "before_meal"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(edit["data"]["medication"]["timing"], "before_meal");
    assert_eq!(
        edit["data"]["medication"]["schedule"],
        serde_json::json!(["morning", "evening"])
    );
    assert_eq!(edit["data"]["medication"]["stock"], 3);

    // Add an as_needed med -> should NOT appear in `med due`
    assert!(
        cmd_in(&dir)
            .args(["med", "add", "ibuprofen", "--freq", "as_needed"])
            .output()
            .unwrap()
            .status
            .success()
    );

    // Check `med due`: metformin has 2 remaining doses (morning, evening)
    let due1: Value =
        serde_json::from_slice(&cmd_in(&dir).args(["med", "due"]).output().unwrap().stdout)
            .unwrap();
    assert_eq!(due1["data"]["count"], 1);
    assert_eq!(due1["data"]["due"][0]["name"], "metformin");
    assert_eq!(due1["data"]["due"][0]["remaining_doses"], 2);
    assert_eq!(
        due1["data"]["due"][0]["due_slots"],
        serde_json::json!(["morning", "evening"])
    );

    // Take 1st dose (morning): stock 3 -> 2 (== refill_at => low_stock triggers!)
    let take1: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["med", "take", "metformin", "--tags", "morning"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(take1["data"]["remaining_stock"], 2);
    assert_eq!(take1["data"]["low_stock"], true);
    assert!(
        take1["data"]["refill_alert"]
            .as_str()
            .unwrap()
            .contains("Low stock")
    );

    // Check `med due` now: only "evening" slot remains!
    let due2: Value =
        serde_json::from_slice(&cmd_in(&dir).args(["med", "due"]).output().unwrap().stdout)
            .unwrap();
    assert_eq!(due2["data"]["due"][0]["remaining_doses"], 1);
    assert_eq!(
        due2["data"]["due"][0]["due_slots"],
        serde_json::json!(["evening"])
    );
    assert_eq!(due2["data"]["due"][0]["low_stock"], true);

    // Check `context`: surfaces `medications.due` AND `med_refill` alert!
    let ctx: Value =
        serde_json::from_slice(&cmd_in(&dir).args(["context"]).output().unwrap().stdout).unwrap();
    assert_eq!(
        ctx["data"]["medications"]["due"].as_array().unwrap().len(),
        1
    );
    assert_eq!(
        ctx["data"]["medications"]["due"][0]["due_slots"],
        serde_json::json!(["evening"])
    );
    assert!(
        ctx["data"]["alerts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["type"] == "med_refill"),
        "expected med_refill alert in context.alerts: {:?}",
        ctx["data"]["alerts"]
    );

    // Check `med status` includes refill_alerts
    let st: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["med", "status"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(st["data"]["refill_alerts"].as_array().unwrap().len(), 1);

    // Take 3 more doses -> stock clamps at 0 (2 -> 1 -> 0 -> 0)
    for _ in 0..3 {
        assert!(
            cmd_in(&dir)
                .args(["med", "take", "metformin"])
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    let st_after: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["med", "status", "metformin"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(st_after["data"]["stock"], 0);

    // All doses taken today -> `med due` is now empty
    let due_done: Value =
        serde_json::from_slice(&cmd_in(&dir).args(["med", "due"]).output().unwrap().stdout)
            .unwrap();
    assert_eq!(due_done["data"]["count"], 0);
}
