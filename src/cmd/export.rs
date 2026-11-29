use anyhow::Result;
use chrono::NaiveDate;
use std::path::Path;

use openvital::core::{apple_health, export};
use openvital::db::Database;
use openvital::models::config::Config;
use openvital::output;

pub fn run_export(
    format: &str,
    output_path: Option<&str>,
    metric_type: Option<&str>,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    with_medications: bool,
    human: bool,
) -> Result<()> {
    let config = Config::load()?;
    let tz = config.resolve_tz()?;
    let resolved_type = metric_type.map(|t| config.resolve_alias(t));
    let db = Database::open(&Config::db_path())?;

    let content = match format {
        "csv" => export::to_csv_in_tz(&db, resolved_type.as_deref(), from, to, &tz)?,
        "json" if with_medications => {
            export::to_json_with_medications_in_tz(&db, resolved_type.as_deref(), from, to, &tz)?
        }
        "json" => export::to_json_in_tz(&db, resolved_type.as_deref(), from, to, &tz)?,
        other => anyhow::bail!("unsupported format: {} (expected csv/json)", other),
    };

    if let Some(path) = output_path {
        std::fs::write(path, &content)?;
        if human {
            println!("Exported to {}", path);
        } else {
            let out = output::success(
                "export",
                serde_json::json!({"path": path, "format": format}),
            );
            println!("{}", serde_json::to_string(&out)?);
        }
    } else {
        print!("{}", content);
    }
    Ok(())
}

pub fn run_import(source: &str, file_path: &str, human: bool) -> Result<()> {
    let config = Config::load()?;
    let db = Database::open(&Config::db_path())?;

    match source {
        "apple-health" | "apple_health" => {
            let res = apple_health::import_file(&db, &config, Path::new(file_path))?;
            if human {
                println!(
                    "Imported {} Apple Health entries ({} duplicate(s) skipped) from {}",
                    res.imported, res.skipped_duplicates, file_path
                );
                for (k, v) in &res.by_type {
                    println!("  {}: {}", k, v);
                }
            } else {
                let out = output::success(
                    "import",
                    serde_json::json!({
                        "source": "apple-health",
                        "file": file_path,
                        "imported": res.imported,
                        "skipped_duplicates": res.skipped_duplicates,
                        "by_type": res.by_type,
                    }),
                );
                println!("{}", serde_json::to_string(&out)?);
            }
        }
        "json" => {
            let content = std::fs::read_to_string(file_path)?;
            let (metric_count, med_count) = export::import_json_auto(&db, &content)?;
            if human {
                println!(
                    "Imported {} metrics, {} medications from {}",
                    metric_count, med_count, file_path
                );
            } else {
                let out = output::success(
                    "import",
                    serde_json::json!({"metric_count": metric_count, "medication_count": med_count, "source": source, "file": file_path}),
                );
                println!("{}", serde_json::to_string(&out)?);
            }
        }
        "csv" => {
            let content = std::fs::read_to_string(file_path)?;
            let count = export::import_csv(&db, &content)?;
            if human {
                println!("Imported {} entries from {}", count, file_path);
            } else {
                let out = output::success(
                    "import",
                    serde_json::json!({"count": count, "source": source, "file": file_path}),
                );
                println!("{}", serde_json::to_string(&out)?);
            }
        }
        other => anyhow::bail!(
            "unsupported import source: {} (expected csv, json, or apple-health)",
            other
        ),
    }
    Ok(())
}
