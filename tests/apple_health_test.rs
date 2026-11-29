use assert_cmd::Command;
use serde_json::Value;
use std::io::Write;
use tempfile::TempDir;

#[allow(deprecated)]
fn cmd_in(dir: &TempDir) -> Command {
    let mut cmd = Command::cargo_bin("openvital").unwrap();
    cmd.env("OPENVITAL_HOME", dir.path());
    cmd
}

const SAMPLE_APPLE_HEALTH_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<HealthData locale="en_US">
  <Record type="HKQuantityTypeIdentifierBodyMass" sourceName="Scale" unit="kg" startDate="2026-11-29 00:30:00 +0800" endDate="2026-11-29 00:30:00 +0800" value="73.2"/>
  <Record type="HKQuantityTypeIdentifierBodyMass" sourceName="Scale" unit="lb" startDate="2026-11-28 08:00:00 +0800" endDate="2026-11-28 08:00:00 +0800" value="162.0"/>
  <Record type="HKQuantityTypeIdentifierStepCount" sourceName="iPhone" unit="count" startDate="2026-11-29 00:15:00 +0800" endDate="2026-11-29 00:25:00 +0800" value="1200"/>
  <Record type="HKQuantityTypeIdentifierStepCount" sourceName="iPhone" unit="count" startDate="2026-11-29 09:00:00 +0800" endDate="2026-11-29 09:30:00 +0800" value="4300"/>
  <Record type="HKCategoryTypeIdentifierSleepAnalysis" sourceName="Apple Watch" startDate="2026-11-28 23:00:00 +0800" endDate="2026-11-29 07:00:00 +0800" value="HKCategoryValueSleepAnalysisInBed"/>
  <Record type="HKCategoryTypeIdentifierSleepAnalysis" sourceName="Apple Watch" startDate="2026-11-28 23:30:00 +0800" endDate="2026-11-29 03:30:00 +0800" value="HKCategoryValueSleepAnalysisAsleepCore"/>
  <Record type="HKCategoryTypeIdentifierSleepAnalysis" sourceName="Apple Watch" startDate="2026-11-29 03:30:00 +0800" endDate="2026-11-29 04:00:00 +0800" value="HKCategoryValueSleepAnalysisAwake"/>
  <Record type="HKCategoryTypeIdentifierSleepAnalysis" sourceName="Apple Watch" startDate="2026-11-29 04:00:00 +0800" endDate="2026-11-29 07:00:00 +0800" value="HKCategoryValueSleepAnalysisAsleepDeep"/>
  <Record type="HKQuantityTypeIdentifierHeartRate" sourceName="Apple Watch" unit="count/min" startDate="2026-11-29 08:00:00 +0800" endDate="2026-11-29 08:00:00 +0800" value="64"/>
  <Record type="HKQuantityTypeIdentifierDistanceWalkingRunning" sourceName="iPhone" unit="km" startDate="2026-11-29 09:00:00 +0800" endDate="2026-11-29 09:30:00 +0800" value="3.2"/>
</HealthData>
"#;

#[test]
fn apple_health_xml_import_timezone_and_dedup() {
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "timezone = \"Asia/Shanghai\"\n",
    )
    .unwrap();

    let xml_path = dir.path().join("export.xml");
    std::fs::write(&xml_path, SAMPLE_APPLE_HEALTH_XML).unwrap();

    // First import: 2 weight + 1 daily steps (5500) + 1 sleep_hours (4h + 3h = 7h) + 1 heart_rate = 5 entries
    let out1: Value = serde_json::from_slice(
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
    assert_eq!(out1["status"], "ok");
    assert_eq!(out1["data"]["imported"], 5);
    assert_eq!(out1["data"]["skipped_duplicates"], 0);
    assert_eq!(out1["data"]["by_type"]["weight"], 2);
    assert_eq!(out1["data"]["by_type"]["steps"], 1);
    assert_eq!(out1["data"]["by_type"]["sleep_hours"], 1);
    assert_eq!(out1["data"]["by_type"]["heart_rate"], 1);

    // Check daily steps sum on 2026-11-29 (1200 at 00:15+08 + 4300 at 09:00+08 = 5500)
    let show_29: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["show", "--date", "2026-11-29"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let entries = show_29["data"]["entries"].as_array().unwrap();
    let steps = entries.iter().find(|e| e["type"] == "steps").unwrap();
    assert_eq!(steps["value"], 5500.0);

    // Check sleep_hours excludes InBed and Awake -> 4h + 3h = 7.0 hours
    let sleep = entries.iter().find(|e| e["type"] == "sleep_hours").unwrap();
    assert_eq!(sleep["value"], 7.0);

    // Check weight lb->kg conversion on 2026-11-28 (162 lb ≈ 73.48 kg)
    let show_28: Value = serde_json::from_slice(
        &cmd_in(&dir)
            .args(["show", "--date", "2026-11-28"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let w28 = show_28["data"]["entries"][0]["value"].as_f64().unwrap();
    assert!(
        (w28 - 73.48).abs() < 0.05,
        "expected ~73.48 kg, got {}",
        w28
    );

    // Second import of the same XML: 0 new, 5 duplicates skipped!
    let out2: Value = serde_json::from_slice(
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
    assert_eq!(out2["data"]["imported"], 0);
    assert_eq!(out2["data"]["skipped_duplicates"], 5);
}

#[test]
fn apple_health_zip_import_works_and_supports_human_output() {
    let dir = TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "timezone = \"Asia/Shanghai\"\n",
    )
    .unwrap();

    let zip_path = dir.path().join("export.zip");
    {
        let file = std::fs::File::create(&zip_path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        zip.start_file("apple_health_export/export.xml", options)
            .unwrap();
        zip.write_all(SAMPLE_APPLE_HEALTH_XML.as_bytes()).unwrap();
        zip.finish().unwrap();
    }

    let out = cmd_in(&dir)
        .args([
            "--human",
            "import",
            "--source",
            "apple-health",
            "--file",
            zip_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Imported 5 Apple Health entries"));
}
