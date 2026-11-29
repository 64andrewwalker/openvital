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
fn log_edit_delete_and_purge_workflow() {
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "timezone = \"Asia/Shanghai\"\n",
    )
    .unwrap();

    // Log 3 entries
    let e1: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args([
                "log",
                "weight",
                "75.0",
                "--note",
                "initial",
                "--tags",
                "morning,fasted",
                "--date",
                "2026-11-10",
            ])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let id1 = e1["data"]["entry"]["id"].as_str().unwrap().to_string();

    let e2: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args([
                "log",
                "weight",
                "74.0",
                "--date",
                "2026-11-28T23:30:00+08:00",
            ])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let _id2 = e2["data"]["entry"]["id"].as_str().unwrap().to_string();

    // 2026-11-29T00:30:00+08:00 is on 2026-11-29 in Asia/Shanghai -> must survive purge --before 2026-11-29!
    let e3: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args([
                "log",
                "weight",
                "73.5",
                "--date",
                "2026-11-29T00:30:00+08:00",
            ])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let id3 = e3["data"]["entry"]["id"].as_str().unwrap().to_string();

    // Partial edit on entry 1: only change value -> note & tags preserved!
    let edit: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["log", "edit", &id1, "--value", "74.8"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(edit["status"], "ok");
    assert_eq!(edit["data"]["entry"]["value"], 74.8);
    assert_eq!(edit["data"]["entry"]["note"], "initial");
    assert_eq!(
        edit["data"]["entry"]["tags"],
        serde_json::json!(["morning", "fasted"])
    );

    // Edit non-existent ID fails cleanly
    assert!(
        !cmd_in(&dir)
            .args(["log", "edit", "no-such-id", "--value", "70"])
            .output()
            .unwrap()
            .status
            .success()
    );

    // Dry-run purge before 2026-11-29: matches 2 entries (Nov 10 + Nov 28 23:30+08), deletes 0!
    let dry: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["log", "purge", "--before", "2026-11-29"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(dry["data"]["dry_run"], true);
    assert_eq!(dry["data"]["matched"], 2);
    assert_eq!(dry["data"]["deleted"], 0);

    // Verify all 3 still exist
    let show_before: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["show", "weight", "--last", "10"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(show_before["data"]["entries"].as_array().unwrap().len(), 3);

    // Confirmed purge with --yes deletes the 2 entries before 2026-11-29 and keeps Nov 29 00:30+08!
    let purged: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["log", "purge", "--before", "2026-11-29", "--yes"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(purged["data"]["dry_run"], false);
    assert_eq!(purged["data"]["deleted"], 2);

    let show_after: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["show", "weight", "--last", "10"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(show_after["data"]["entries"].as_array().unwrap().len(), 1);
    assert_eq!(show_after["data"]["entries"][0]["id"], id3);

    // Delete remaining entry by ID
    let del: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["log", "delete", &id3])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(del["data"]["deleted"], true);

    // Deleting again fails cleanly
    assert!(
        !cmd_in(&dir)
            .args(["log", "delete", &id3])
            .output()
            .unwrap()
            .status
            .success()
    );
}
