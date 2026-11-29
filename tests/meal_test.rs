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
fn meal_crud_summary_and_targets_precedence() {
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "timezone = \"Asia/Shanghai\"\n",
    )
    .unwrap();

    // Set a daily goal for calories_in (2000) and protein_g (100)
    assert!(
        cmd_in(&dir)
            .args(["goal", "set", "calories_in", "2000", "below", "daily"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        cmd_in(&dir)
            .args(["goal", "set", "protein_g", "100", "above", "daily"])
            .output()
            .unwrap()
            .status
            .success()
    );

    // Set [profile] calorie_budget = 1600 (overrides goal!), fat_limit_g = 50, fruit_limit_g = 200
    // Leave protein_target_g unset in profile -> should fall back to active daily goal (100)!
    assert!(
        cmd_in(&dir)
            .args([
                "profile",
                "set",
                "--calorie-budget",
                "1600",
                "--fat-limit-g",
                "50",
                "--fruit-limit-g",
                "200",
            ])
            .output()
            .unwrap()
            .status
            .success()
    );

    // Invalid slot rejected
    let bad = cmd_in(&dir)
        .args(["meal", "add", "--slot", "brunch", "--name", "Eggs"])
        .output()
        .unwrap();
    assert!(!bad.status.success());

    // Add breakfast and lunch on 2026-11-29
    let add1: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args([
                "meal",
                "add",
                "--slot",
                "breakfast",
                "--name",
                "Oats & Egg Whites",
                "--kcal",
                "420",
                "--protein",
                "32",
                "--carbs",
                "48",
                "--fat",
                "9",
                "--veggies",
                "100",
                "--fiber",
                "8.5",
                "--fruit-g",
                "80",
                "--tags",
                "high-protein,clean",
                "--note",
                "with black coffee",
                "--date",
                "2026-11-29",
                "--source",
                "agent",
            ])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(add1["status"], "ok");
    let id1 = add1["data"]["meal"]["id"].as_str().unwrap().to_string();
    assert_eq!(add1["data"]["meal"]["veggies_g"], 100.0);
    assert_eq!(add1["data"]["meal"]["fiber_g"], 8.5);
    assert_eq!(add1["data"]["meal"]["fruit_g"], 80.0);

    let add2: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args([
                "meal",
                "add",
                "--slot",
                "lunch",
                "--name",
                "Chicken Salad",
                "--kcal",
                "580",
                "--protein",
                "45",
                "--carbs",
                "30",
                "--fat",
                "20",
                "--veggies",
                "250",
                "--fiber",
                "10",
                "--fruit-g",
                "50",
                "--date",
                "2026-11-29",
            ])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(add2["status"], "ok");
    let id2 = add2["data"]["meal"]["id"].as_str().unwrap().to_string();

    // Summary check
    let summary: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["meal", "summary", "--date", "2026-11-29"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(summary["data"]["meal_count"], 2);
    assert_eq!(summary["data"]["totals"]["kcal"], 1000.0);
    assert_eq!(summary["data"]["totals"]["protein_g"], 77.0);
    assert_eq!(summary["data"]["totals"]["veggies_g"], 350.0);
    assert_eq!(summary["data"]["totals"]["fiber_g"], 18.5);
    assert_eq!(summary["data"]["totals"]["fruit_g"], 130.0);
    assert_eq!(summary["data"]["by_slot"]["breakfast"]["count"], 1);
    assert_eq!(summary["data"]["by_slot"]["lunch"]["count"], 1);
    // Precedence check: calorie_budget from profile (1600), protein from goal (100)
    assert_eq!(summary["data"]["targets"]["calorie_budget"], 1600.0);
    assert_eq!(
        summary["data"]["targets"]["sources"]["calorie_budget"],
        "profile"
    );
    assert_eq!(summary["data"]["targets"]["protein_target_g"], 100.0);
    assert_eq!(
        summary["data"]["targets"]["sources"]["protein_target_g"],
        "goal"
    );
    assert_eq!(
        summary["data"]["remaining"]["calorie_remaining_kcal"],
        600.0
    );
    assert_eq!(summary["data"]["remaining"]["protein_remaining_g"], 23.0);
    assert_eq!(summary["data"]["remaining"]["fat_remaining_g"], 21.0);
    assert_eq!(summary["data"]["remaining"]["fruit_remaining_g"], 70.0);

    // Human mode spot-check
    let human = cmd_in(&dir)
        .args(["--human", "meal", "summary", "--date", "2026-11-29"])
        .output()
        .unwrap();
    assert!(human.status.success());
    let human_str = String::from_utf8_lossy(&human.stdout);
    assert!(human_str.contains("1000 kcal"));
    assert!(human_str.contains("Veggies: 350g"));
    assert!(human_str.contains("Fiber: 18.5g"));

    // Edit meal 1 partially (only kcal & note)
    let edit: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args([
                "meal",
                "edit",
                &id1,
                "--kcal",
                "450",
                "--note",
                "added almond milk",
            ])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(edit["data"]["meal"]["kcal"], 450.0);
    assert_eq!(edit["data"]["meal"]["protein_g"], 32.0);
    assert_eq!(edit["data"]["meal"]["note"], "added almond milk");

    // Delete meal 2
    let del: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["meal", "delete", &id2])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(del["data"]["deleted"], true);

    // Deleting non-existent meal fails cleanly
    assert!(
        !cmd_in(&dir)
            .args(["meal", "delete", "missing-id"])
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[test]
fn meal_presets_scale_and_overrides() {
    let dir = TempDir::new().unwrap();

    // Add preset
    let p: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args([
                "meal",
                "preset",
                "add",
                "--name",
                "protein-shake",
                "--slot",
                "snack",
                "--kcal",
                "200",
                "--protein",
                "30",
                "--carbs",
                "10",
                "--fat",
                "4",
                "--tags",
                "whey,post-workout",
                "--note",
                "1 scoop",
            ])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(p["status"], "ok");

    // List presets
    let list: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["meal", "preset", "list"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(list["data"]["count"], 1);

    // Add meal from preset with --scale 1.5 and explicit overrides (--slot, --kcal, --note)
    let m: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args([
                "meal",
                "add",
                "--preset",
                "protein-shake",
                "--scale",
                "1.5",
                "--slot",
                "breakfast",
                "--kcal",
                "320",
                "--note",
                "1.5 scoops with banana",
            ])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(m["status"], "ok");
    assert_eq!(m["data"]["meal"]["slot"], "breakfast");
    assert_eq!(m["data"]["meal"]["name"], "protein-shake");
    assert_eq!(m["data"]["meal"]["kcal"], 320.0); // explicit override
    assert_eq!(m["data"]["meal"]["protein_g"], 45.0); // 30 * 1.5
    assert_eq!(m["data"]["meal"]["carbs_g"], 15.0); // 10 * 1.5
    assert_eq!(m["data"]["meal"]["fat_g"], 6.0); // 4 * 1.5
    assert_eq!(m["data"]["meal"]["preset_name"], "protein-shake");

    // Delete preset
    assert!(
        cmd_in(&dir)
            .args(["meal", "preset", "delete", "protein-shake"])
            .output()
            .unwrap()
            .status
            .success()
    );
    let list_after: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["meal", "preset", "list"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(list_after["data"]["count"], 0);
}

#[test]
fn metric_consistency_guard_meal_and_legacy_calories_in_no_double_count() {
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "timezone = \"Asia/Shanghai\"\n",
    )
    .unwrap();

    // Add a structured meal (500 kcal)
    assert!(
        cmd_in(&dir)
            .args([
                "meal",
                "add",
                "--slot",
                "lunch",
                "--name",
                "Salmon Bowl",
                "--kcal",
                "500",
                "--date",
                "2026-11-29",
            ])
            .output()
            .unwrap()
            .status
            .success()
    );

    // Ensure `show calories_in` did NOT get a duplicate row from `meal add`
    let show_cal: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["show", "calories_in"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert!(show_cal["data"]["entries"].as_array().unwrap().is_empty());

    // Now log a legacy `calories_in` entry (200 kcal) on the same date
    assert!(
        cmd_in(&dir)
            .args(["log", "calories_in", "200", "--date", "2026-11-29"])
            .output()
            .unwrap()
            .status
            .success()
    );

    // meal summary reports 500 meal kcal, 200 legacy kcal, 700 effective kcal (zero double-counting!)
    let summary: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["meal", "summary", "--date", "2026-11-29"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(summary["data"]["totals"]["kcal"], 500.0);
    assert_eq!(summary["data"]["legacy_calories_in_kcal"], 200.0);
    assert_eq!(summary["data"]["effective_kcal"], 700.0);

    // trend calories_in combines disjoint sources per day = 700.0 (NOT 1200, NOT 200)
    let trend: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["trend", "calories_in", "--period", "daily"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    assert_eq!(trend["data"]["data"].as_array().unwrap().len(), 1);
    assert_eq!(trend["data"]["data"][0]["avg"], 700.0);
}
