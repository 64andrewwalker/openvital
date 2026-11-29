use anyhow::Result;
use chrono::{Datelike, NaiveDate};

use openvital::core::report;
use openvital::core::tz::AppTz;
use openvital::db::Database;
use openvital::models::config::Config;
use openvital::output;

pub fn run(
    period: Option<&str>,
    month: Option<&str>,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    human: bool,
) -> Result<()> {
    let config = Config::load()?;
    let tz = config.resolve_tz()?;
    let db = Database::open(&Config::db_path())?;

    let (from_date, to_date) = resolve_range(period, month, from, to, &tz)?;
    let result = report::generate_in_tz(&db, from_date, to_date, &tz)?;

    if human {
        println!(
            "=== OpenVital Report: {} to {} ===\n",
            result.from, result.to
        );
        println!(
            "  Days with entries: {} | Total entries: {}",
            result.days_with_entries, result.total_entries
        );
        if !result.has_data {
            println!("\n  No data in this period.");
        } else if !result.metrics.is_empty() {
            println!();
            for s in &result.metrics {
                let (avg, _) =
                    openvital::core::units::to_display(s.avg, &s.metric_type, &config.units);
                let (min, _) =
                    openvital::core::units::to_display(s.min, &s.metric_type, &config.units);
                let (max, unit) =
                    openvital::core::units::to_display(s.max, &s.metric_type, &config.units);
                println!(
                    "  {:16} | avg: {:8.1} min: {:8.1} max: {:8.1} (n={}) [{}]",
                    s.metric_type, avg, min, max, s.count, unit
                );
            }
        }
        if let Some(ref m) = result.meals {
            println!(
                "\n  Meals: {} across {} day(s) | avg {:.0} kcal/day | P {:.1}g C {:.1}g F {:.1}g",
                m.meal_count,
                m.days_with_meals,
                m.avg_daily_kcal,
                m.avg_daily_protein_g,
                m.avg_daily_carbs_g,
                m.avg_daily_fat_g
            );
        }
        println!();
    } else {
        let out = output::success("report", serde_json::to_value(&result)?);
        println!("{}", serde_json::to_string(&out)?);
    }
    Ok(())
}

fn resolve_range(
    period: Option<&str>,
    month: Option<&str>,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    tz: &AppTz,
) -> Result<(NaiveDate, NaiveDate)> {
    if let (Some(f), Some(t)) = (from, to) {
        return Ok((f, t));
    }

    let today = tz.today();

    match period.unwrap_or("week") {
        "week" => {
            let from = openvital::core::tz::checked_sub_days(today, 6, "period")?;
            Ok((from, today))
        }
        "month" => {
            if let Some(m) = month {
                let parts: Vec<&str> = m.split('-').collect();
                if parts.len() == 2 {
                    let year: i32 = parts[0].parse()?;
                    let mon: u32 = parts[1].parse()?;
                    let first = NaiveDate::from_ymd_opt(year, mon, 1)
                        .ok_or_else(|| anyhow::anyhow!("invalid month: {}", m))?;
                    openvital::core::tz::validate_supported_date(first)?;
                    let next_month = if mon == 12 {
                        NaiveDate::from_ymd_opt(
                            year.checked_add(1)
                                .ok_or_else(|| anyhow::anyhow!("invalid month: {}", m))?,
                            1,
                            1,
                        )
                    } else {
                        NaiveDate::from_ymd_opt(year, mon + 1, 1)
                    }
                    .ok_or_else(|| anyhow::anyhow!("invalid month: {}", m))?;
                    let last = openvital::core::tz::checked_sub_days(next_month, 1, "month")?;
                    Ok((first, last))
                } else {
                    anyhow::bail!("invalid month format: {} (expected YYYY-MM)", m)
                }
            } else {
                let first = NaiveDate::from_ymd_opt(today.year(), today.month(), 1).unwrap();
                Ok((first, today))
            }
        }
        other => anyhow::bail!("invalid period: {} (expected week/month)", other),
    }
}
