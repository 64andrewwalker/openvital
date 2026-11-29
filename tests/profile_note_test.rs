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
fn profile_persists_existing_conditions_and_surfaces_in_context() {
    let dir = TempDir::new().unwrap();
    // Pre-existing v0.5.0 config.toml with conditions
    std::fs::write(
        dir.path().join("config.toml"),
        "timezone = \"Asia/Shanghai\"\n\n[profile]\nconditions = [\"fatty_liver\", \"mild_hypertension\"]\n",
    )
    .unwrap();

    // Update new profile fields WITHOUT touching conditions
    let set_out: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args([
                "profile",
                "set",
                "--height-cm",
                "175",
                "--sex",
                "male",
                "--birth-year",
                "1994",
                "--activity-level",
                "moderate",
                "--calorie-budget",
                "1750",
                "--protein-target-g",
                "130",
                "--fat-limit-g",
                "55",
                "--fruit-limit-g",
                "200",
                "--dietary-rules",
                "no sugary drinks,no late-night snacks",
            ])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(set_out["status"], "ok");
    let p = &set_out["data"]["profile"];
    assert_eq!(p["height_cm"], 175.0);
    assert_eq!(p["sex"], "male");
    assert_eq!(p["birth_year"], 1994);
    assert_eq!(p["activity_level"], "moderate");
    assert_eq!(p["calorie_budget"], 1750.0);
    assert_eq!(p["protein_target_g"], 130.0);
    assert_eq!(p["fat_limit_g"], 55.0);
    assert_eq!(p["fruit_limit_g"], 200.0);
    assert_eq!(
        p["conditions"],
        serde_json::json!(["fatty_liver", "mild_hypertension"])
    );
    assert_eq!(
        p["dietary_rules"],
        serde_json::json!(["no sugary drinks", "no late-night snacks"])
    );

    // `profile show --human` works cleanly
    let show_h = cmd_in(&dir)
        .args(["--human", "profile", "show"])
        .output()
        .unwrap();
    assert!(show_h.status.success());
    let s = String::from_utf8_lossy(&show_h.stdout);
    assert!(s.contains("1750 kcal"));
    assert!(s.contains("fatty_liver"));

    // Add notes across categories
    let n1: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args([
                "note",
                "add",
                "Felt energetic after 30min walk",
                "--category",
                "feeling",
                "--tags",
                "walk,energy",
            ])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(n1["status"], "ok");
    let n1_id = n1["data"]["note"]["id"].as_str().unwrap().to_string();

    let n2: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args([
                "note",
                "add",
                "--text",
                "Buy chicken breast and broccoli",
                "--category",
                "shopping",
                "--tags",
                "grocery,protein",
            ])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(n2["status"], "ok");

    // Invalid category fails cleanly
    assert!(
        !cmd_in(&dir)
            .args(["note", "add", "test", "--category", "unknown_cat"])
            .output()
            .unwrap()
            .status
            .success()
    );

    // Filter note list by category and tag
    let by_cat: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["note", "list", "--category", "shopping"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(by_cat["data"]["count"], 1);
    assert_eq!(by_cat["data"]["notes"][0]["category"], "shopping");

    let by_tag: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["note", "list", "--tag", "energy"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(by_tag["data"]["count"], 1);

    // Single-call `openvital context` returns profile + nutrition + notes!
    let ctx: Value =
        serde_json::from_slice(&cmd_in(&dir).args(["context"]).output().unwrap().stdout).unwrap();
    assert_eq!(ctx["data"]["profile"]["calorie_budget"], 1750.0);
    assert_eq!(
        ctx["data"]["profile"]["conditions"],
        serde_json::json!(["fatty_liver", "mild_hypertension"])
    );
    assert_eq!(
        ctx["data"]["nutrition"]["targets"]["calorie_budget"],
        1750.0
    );
    assert_eq!(ctx["data"]["notes"].as_array().unwrap().len(), 2);

    // Delete note 1
    assert!(
        cmd_in(&dir)
            .args(["note", "delete", &n1_id])
            .output()
            .unwrap()
            .status
            .success()
    );
    let after: Value =
        serde_json::from_slice(&cmd_in(&dir).args(["note", "list"]).output().unwrap().stdout)
            .unwrap();
    assert_eq!(after["data"]["count"], 1);
}
