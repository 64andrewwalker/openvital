use anyhow::Result;
use chrono::NaiveDate;
use serde_json::json;

use openvital::core::query::{self, ShowResult};
use openvital::db::Database;
use openvital::models::config::Config;
use openvital::output;
use openvital::output::human;

pub fn run(
    metric_type: Option<&str>,
    last: Option<u32>,
    date_str: Option<&str>,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    human_flag: bool,
) -> Result<()> {
    let config = Config::load()?;
    let tz = config.resolve_tz()?;
    let db = Database::open(&Config::db_path())?;
    let date = match date_str {
        Some(s) => Some(tz.parse_date(s)?),
        None => None,
    };
    let result = query::show_with_range(&db, &config, metric_type, last, date, from, to)?;

    match result {
        ShowResult::ByType {
            metric_type,
            entries,
        } => {
            if human_flag {
                if entries.is_empty() {
                    println!("No entries found for '{}'", metric_type);
                } else {
                    for m in &entries {
                        println!(
                            "{}",
                            human::format_metric_with_units_tz(m, &config.units, &tz)
                        );
                    }
                }
            } else {
                let out =
                    output::success("show", json!({ "type": metric_type, "entries": entries }));
                println!("{}", serde_json::to_string(&out)?);
            }
        }
        ShowResult::ByDate { date, entries } => {
            if human_flag {
                if entries.is_empty() {
                    println!("No entries for {}", date);
                } else {
                    println!("--- {} ---", date);
                    for m in &entries {
                        println!(
                            "{}",
                            human::format_metric_with_units_tz(m, &config.units, &tz)
                        );
                    }
                }
                if metric_type.is_none() {
                    println!("\nTip: use 'show <type>' to see history for a specific metric.");
                }
            } else {
                let out = output::success(
                    "show",
                    json!({ "date": date.to_string(), "entries": entries }),
                );
                println!("{}", serde_json::to_string(&out)?);
            }
        }
    }
    Ok(())
}
